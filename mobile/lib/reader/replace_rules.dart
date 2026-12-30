/// 文字替换规则（v3.6 AC10，照开源阅读的「替换净化」口径）。
///
/// 一条规则 = 查找 / 替换为 / 是否正则 / 作用范围 / 排除范围 / 作用于标题或正文 / 开关 / 顺序。
/// 作用范围留空 = 全部书籍；非空（书名、书链接或本地文件路径）= 只有
/// 书的身份（`bookKey`）包含它时才生效。排除范围命中即本条跳过。
///
/// 数据结构（`SharedPreferences` 键 [ReplaceRuleStore.key]）：
///
/// ```json
/// {
///   "enabled": true,
///   "rules": [
///     {
///       "id": "r1", "name": "去掉广告行", "pattern": "本章未完.*",
///       "replacement": "", "isRegex": true, "scope": "", "excludeScope": "",
///       "scopeTitle": false, "scopeContent": true, "enabled": true, "order": 0
///     }
///   ]
/// }
/// ```
///
/// ## 后续接入用法（正文由后续步骤统一接，本文件不接 reader_screen / page_turn / epub_pdf_view）
///
/// 1. 读规则：`ReplaceRuleStore.load(await SharedPreferences.getInstance())`，
///    拿到 [ReplaceRuleStore]（`enabled == false` 时不做任何替换）。
/// 2. 应用规则：在正文加载后、分页之前调
///    `applyReplaceRules(content, store.rules, bookKey: 书身份)`；
///    目录标题同样替换（传 `isTitle: true`）。
/// 3. 书身份 `bookKey`：在线书用 `bookUrl`（没有就书名），本地 TXT 用文件路径（没有就书名）——
///    「仅本书生效」就是把这个 key 填进规则的 `scope`。
/// 4. 规则变更（管理页保存 / 导入导出）后要通知阅读页重算：清 `_chapterCache`、
///    `_paginatorKey`，按「章节 + 百分比」恢复位置（书签与进度可能轻微偏移）。
///    本地 TXT 保留 `_rawFullText`，重算时不重读文件。
/// 5. PDF 只对 `currentText()`（听书 / 书内搜索）替换，画面不替换。
library;

import 'dart:convert';
import 'dart:isolate';

import 'package:shared_preferences/shared_preferences.dart';

/// 规则执行超时（毫秒）。一条写坏的规则只能放弃自己，不能卡死阅读页。
const int kReplaceRuleTimeoutMs = 2000;

/// 一条替换规则。
class ReplaceRule {
  const ReplaceRule({
    required this.id,
    this.name = '',
    this.pattern = '',
    this.replacement = '',
    this.isRegex = false,
    this.scope = '',
    this.excludeScope = '',
    this.scopeTitle = false,
    this.scopeContent = true,
    this.enabled = true,
    this.order = 0,
  });

  /// 稳定 id（导入导出时用来保留身份）。
  final String id;

  /// 备注名，管理页显示与中文报错用。
  final String name;

  /// 查找内容：字面量或正则表达式。
  final String pattern;

  /// 替换为。
  final String replacement;

  /// 是否为正则。
  final bool isRegex;

  /// 作用范围：留空 = 全部书籍；非空 = 只有 `bookKey` 包含它时才生效。
  final String scope;

  /// 排除范围：`bookKey` 包含它时本条跳过。
  final String excludeScope;

  /// 是否作用于目录标题。
  final bool scopeTitle;

  /// 是否作用于正文。
  final bool scopeContent;

  /// 单条开关。
  final bool enabled;

  /// 执行顺序（小的先执行）。
  final int order;

  ReplaceRule copyWith({
    String? id,
    String? name,
    String? pattern,
    String? replacement,
    bool? isRegex,
    String? scope,
    String? excludeScope,
    bool? scopeTitle,
    bool? scopeContent,
    bool? enabled,
    int? order,
  }) {
    return ReplaceRule(
      id: id ?? this.id,
      name: name ?? this.name,
      pattern: pattern ?? this.pattern,
      replacement: replacement ?? this.replacement,
      isRegex: isRegex ?? this.isRegex,
      scope: scope ?? this.scope,
      excludeScope: excludeScope ?? this.excludeScope,
      scopeTitle: scopeTitle ?? this.scopeTitle,
      scopeContent: scopeContent ?? this.scopeContent,
      enabled: enabled ?? this.enabled,
      order: order ?? this.order,
    );
  }

  Map<String, Object?> toJson() => <String, Object?>{
        'id': id,
        'name': name,
        'pattern': pattern,
        'replacement': replacement,
        'isRegex': isRegex,
        'scope': scope,
        'excludeScope': excludeScope,
        'scopeTitle': scopeTitle,
        'scopeContent': scopeContent,
        'enabled': enabled,
        'order': order,
      };

  /// 解析一条规则；缺字段取默认值，缺 `id` 时返回 `null`（没有稳定身份）。
  static ReplaceRule? fromJson(Map<dynamic, dynamic> raw) {
    final String? id = _string(raw['id']);
    if (id == null || id.isEmpty) return null;
    return ReplaceRule(
      id: id,
      name: _string(raw['name']) ?? '',
      pattern: _string(raw['pattern']) ?? '',
      replacement: _string(raw['replacement']) ?? '',
      isRegex: _bool(raw['isRegex']) ?? false,
      scope: _string(raw['scope']) ?? '',
      excludeScope: _string(raw['excludeScope']) ?? '',
      scopeTitle: _bool(raw['scopeTitle']) ?? false,
      scopeContent: _bool(raw['scopeContent']) ?? true,
      enabled: _bool(raw['enabled']) ?? true,
      order: _int(raw['order']) ?? 0,
    );
  }

  static String? _string(Object? value) => value == null ? null : '$value';
  static bool? _bool(Object? value) => value is bool ? value : null;
  static int? _int(Object? value) => value is num ? value.toInt() : null;
}

/// 规则集合 + 总开关。
class ReplaceRuleStore {
  const ReplaceRuleStore({this.enabled = true, this.rules = const <ReplaceRule>[]});

  /// `SharedPreferences` 键。
  static const String key = 'reader_replace_rules';

  /// 全局开关：关掉后正文完全不动。
  final bool enabled;

  /// 规则列表（执行顺序看 [ReplaceRule.order]）。
  final List<ReplaceRule> rules;

  /// 是否有任意一条可用规则（总开关开着，且存在启用、查找非空的规则）。
  bool get hasActiveRules {
    if (!enabled) return false;
    return rules.any((ReplaceRule rule) => rule.enabled && rule.pattern.isNotEmpty);
  }

  /// 按 [ReplaceRule.order] 升序排列（同 order 保持原顺序）。
  List<ReplaceRule> get sortedRules {
    final List<ReplaceRule> copy = List<ReplaceRule>.of(rules);
    copy.sort((ReplaceRule a, ReplaceRule b) => a.order.compareTo(b.order));
    return copy;
  }

  /// 为指定书挑出要同步给开源阅读的规则（v3.12 AC1）。
  ///
  /// 总开关 [enabled] 关掉 → 空；每条必须开启（[ReplaceRule.enabled]）且作用于
  /// 正文或标题（`scopeContent || scopeTitle`）；[ReplaceRule.scope] 非空时
  /// `bookKey` 或 `title` 包含它才生效；[ReplaceRule.excludeScope] 命中
  /// （`bookKey` 或 `title` 包含它）则跳过；结果按 [ReplaceRule.order] 升序。
  List<ReplaceRule> rulesForBook({
    required String bookKey,
    required String title,
  }) {
    if (!enabled) return const <ReplaceRule>[];
    final List<ReplaceRule> result = <ReplaceRule>[];
    for (final ReplaceRule rule in rules) {
      if (!rule.enabled || !(rule.scopeContent || rule.scopeTitle)) continue;
      final String scope = rule.scope.trim();
      if (scope.isNotEmpty && !_scopeMatches(scope, bookKey, title)) {
        continue;
      }
      final String exclude = rule.excludeScope.trim();
      if (exclude.isNotEmpty && _scopeMatches(exclude, bookKey, title)) {
        continue;
      }
      result.add(rule);
    }
    result.sort((ReplaceRule a, ReplaceRule b) => a.order.compareTo(b.order));
    return result;
  }

  /// v3.13 AC2：作用范围 / 排除范围是否命中这本书。
  ///
  /// 除了原有的「包含」匹配，还把两边都归一化成「最后一个路径段、去掉导入临时前缀
  /// `import_<数字>_`、去掉扩展名」再比较——这样：
  /// - 作用范围填书名（`三体`）→ 命中；
  /// - 填导入时的临时路径（`.../import_1730000_三体.txt`）→ 书重导入换了时间戳也命中；
  /// - 填开源阅读的拷贝路径（`.../legado/三体.txt`）→ 命中。
  static bool _scopeMatches(String scope, String bookKey, String title) =>
      scopeMatches(scope, bookKey, title);

  /// 公开版（给 [applyReplaceRules] 用）：规则作用范围是否命中这本书。
  static bool scopeMatches(String scope, String bookKey, String title) {
    if (bookKey.contains(scope) || title.contains(scope)) return true;
    final String s = _normScopeName(scope);
    if (s.isEmpty) return false;
    final String k = _normScopeName(bookKey);
    final String t = _normScopeName(title);
    return _nameMatches(s, k) || _nameMatches(s, t);
  }

  /// 取最后一个路径段，去掉 `import_<数字>_` 前缀。
  static String _normScopeName(String raw) {
    final String segment = raw.replaceAll('\\', '/').split('/').last.trim();
    return segment.replaceFirst(RegExp(r'^import_\d+_'), '');
  }

  /// 两边按「带扩展名 / 不带扩展名」互相比较；只在归一化名非空时用。
  static bool _nameMatches(String scopeName, String candidate) {
    if (candidate.isEmpty) return false;
    if (candidate == scopeName) return true;
    final String sBase = _stripExt(scopeName);
    final String cBase = _stripExt(candidate);
    return (sBase.isNotEmpty && sBase == candidate) ||
        (cBase.isNotEmpty && cBase == scopeName) ||
        (sBase.isNotEmpty && cBase.isNotEmpty && sBase == cBase);
  }

  static String _stripExt(String name) {
    final int dot = name.lastIndexOf('.');
    return dot > 0 ? name.substring(0, dot) : name;
  }

  String encodeJson() => jsonEncode(toJson());

  Map<String, Object?> toJson() => <String, Object?>{
        'enabled': enabled,
        'rules': <Object?>[for (final ReplaceRule rule in rules) rule.toJson()],
      };

  /// 解析存储 / 导入的 JSON。坏数据容错：
  /// 顶层不是对象、`rules` 不是数组、单条不是对象或缺 `id` 都丢弃，其余照收。
  factory ReplaceRuleStore.fromJson(Object? raw) {
    if (raw is String) {
      try {
        raw = jsonDecode(raw);
      } catch (_) {
        return const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
      }
    }
    if (raw is! Map) {
      return const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    }
    final bool enabled = _bool(raw['enabled']) ?? true;
    final List<ReplaceRule> rules = <ReplaceRule>[];
    final Object? rawRules = raw['rules'];
    if (rawRules is List) {
      for (final Object? entry in rawRules) {
        if (entry is! Map) continue;
        final ReplaceRule? rule =
            ReplaceRule.fromJson(Map<dynamic, dynamic>.from(entry));
        if (rule != null) rules.add(rule);
      }
    }
    return ReplaceRuleStore(enabled: enabled, rules: rules);
  }

  static bool? _bool(Object? value) => value is bool ? value : null;

  /// 从 `SharedPreferences` 读；键不存在或内容损坏都返回「全开 + 空规则」，不抛异常。
  static ReplaceRuleStore load(SharedPreferences prefs) {
    final String? raw = prefs.getString(key);
    if (raw == null || raw.isEmpty) {
      return const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    }
    try {
      return ReplaceRuleStore.fromJson(jsonDecode(raw));
    } catch (_) {
      return const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    }
  }

  /// 整体写回（覆盖写，保证「读到的一定是我写的」）。
  Future<void> persist(SharedPreferences prefs) async {
    await prefs.setString(key, encodeJson());
  }

  /// 导出为可复制 / 可分享的 JSON 文本。
  String exportJson({bool pretty = true}) => pretty
      ? const JsonEncoder.withIndent('  ').convert(toJson())
      : encodeJson();

  /// 导入：返回解析出的规则集合；JSON 完全无法解析（或没有 `rules` 数组）时返回 `null`，
  /// 由调用方给出中文提示。
  static ReplaceRuleStore? importJson(String text) {
    Object? decoded;
    try {
      decoded = jsonDecode(text);
    } catch (_) {
      return null;
    }
    if (decoded is! Map) return null;
    final Object? rules = decoded['rules'];
    if (rules is! List) return null;
    return ReplaceRuleStore.fromJson(decoded);
  }
}

/// 一段文本应用规则后的结果。
class ReplaceResult {
  const ReplaceResult({
    required this.text,
    this.effectiveIds = const <String>[],
    this.skipped = const <String>[],
  });

  /// 替换后的文本。
  final String text;

  /// 本次真正执行过的规则 id。
  final List<String> effectiveIds;

  /// 本次因作用范围 / 排除范围 / 正则执行失败而跳过的规则 id。
  final List<String> skipped;
}

/// 正则合法性校验结果。
class ReplaceRuleValidation {
  const ReplaceRuleValidation({required this.ok, this.message = ''});

  final bool ok;
  final String message;
}

/// 保存前校验一条规则：正则语法 + Dart 不支持的后行断言。
///
/// 错误文案是中文并带上规则名，界面可以直接展示。
ReplaceRuleValidation validateReplaceRule(ReplaceRule rule) {
  final String name = rule.name.trim().isEmpty ? '（未命名规则）' : rule.name.trim();
  if (!rule.isRegex) return const ReplaceRuleValidation(ok: true);
  if (rule.pattern.trim().isEmpty) {
    return ReplaceRuleValidation(ok: false, message: '规则「$name」：正则模式不能为空。');
  }
  if (rule.pattern.contains('(?<=')) {
    return ReplaceRuleValidation(
      ok: false,
      message:
          '规则「$name」：Dart 正则不支持后行断言 (?<= ，请换种写法（例如把要判断的内容写进模式里）。',
    );
  }
  if (rule.pattern.contains('(?<!')) {
    return ReplaceRuleValidation(
      ok: false,
      message:
          '规则「$name」：Dart 正则不支持后行断言 (?<! ，请换种写法（例如把要判断的内容写进模式里）。',
    );
  }
  try {
    RegExp(rule.pattern);
  } catch (error) {
    return ReplaceRuleValidation(
      ok: false,
      message: '规则「$name」：正则表达式写错了（$error）。',
    );
  }
  return const ReplaceRuleValidation(ok: true);
}

/// v3.14：保存前给用户的「可能匹配不到」提示（只提醒，不阻止保存）。
///
/// 依据：开源阅读打开 EPUB 时先把 HTML 转成纯文本（行内标签删掉、块级标签变换行和缩进、
/// `&nbsp;` 等实体还原成字符），然后才套规则；匹配区分大小写。
List<String> replaceRuleHints(ReplaceRule rule) {
  final List<String> hints = <String>[];
  final String p = rule.pattern;
  if (p.isEmpty) return hints;
  if (RegExp(r'&[a-zA-Z#0-9]+;').hasMatch(p)) {
    hints.add('查找内容里有 &nbsp; 这类网页转义写法：打开书时它已经变回空格或符号，请改成实际显示的文字。');
  }
  if (p.contains('<') || p.contains('>')) {
    hints.add('查找内容里带 < 或 >：开源阅读打开书时会先把排版标签去掉，正文里只剩纯文字，不需要写标签。');
  }
  if (p.contains('\n') || p.contains('\r')) {
    hints.add('查找内容里有换行：打开书时整段会先拼成纯文字，跨行内容可能匹配不到，建议只匹配一句话里的文字。');
  }
  if (p != p.trim()) {
    hints.add('查找内容开头或结尾有空格 / 换行：打开书时段首段尾的空白会被去掉，建议删掉首尾空白。');
  }
  if (!rule.isRegex && RegExp(r'[A-Za-z]').hasMatch(p)) {
    hints.add('普通文字查找区分大小写（Crimestop 和 crimestop 算两个词）；要不分大小写，请勾「按正则匹配」并写成 (?i)原文字。');
  }
  return hints;
}

/// 纯函数：按顺序对一段文本执行所有适用规则。
///
/// - 按 [ReplaceRule.order] 升序执行（同 order 保持传入顺序）；
/// - 单条开关关着、查找内容为空的规则不执行；
/// - 作用域：[isTitle] 为真时看 [ReplaceRule.scopeTitle]，否则看 [ReplaceRule.scopeContent]；
/// - [ReplaceRule.scope] 留空 = 全部书籍；非空时只有 [bookKey] 包含它才执行；
/// - [ReplaceRule.excludeScope] 非空且 [bookKey] 包含它则本条跳过；
/// - 字面量用 `replaceAll`（不做转义），正则用 `RegExp`；
/// - 正则在独立 isolate 里执行，超时（默认 [kReplaceRuleTimeoutMs] 毫秒）或异常时
///   本条跳过并用原文，避免一条写坏的规则卡死阅读页。
Future<ReplaceResult> applyReplaceRules(
  String text,
  List<ReplaceRule> rules, {
  required String bookKey,
  String title = '',
  bool isTitle = false,
  int timeoutMs = kReplaceRuleTimeoutMs,
}) async {
  if (text.isEmpty || rules.isEmpty) {
    return ReplaceResult(text: text);
  }
  final List<ReplaceRule> ordered = <ReplaceRule>[...rules]
    ..sort((ReplaceRule a, ReplaceRule b) => a.order.compareTo(b.order));
  String current = text;
  final List<String> effective = <String>[];
  final List<String> skipped = <String>[];
  for (final ReplaceRule rule in ordered) {
    if (!rule.enabled || rule.pattern.isEmpty) continue;
    final bool inScope = isTitle ? rule.scopeTitle : rule.scopeContent;
    if (!inScope) {
      skipped.add(rule.id);
      continue;
    }
    // v3.14：与 rulesForBook 同一口径（书名 / 旧路径 / 拷贝路径 / 带不带扩展名都算命中），
    // 以前自带阅读器这里只做原始 bookKey.contains，导致「仅本书」填书名时被跳过。
    final String scope = rule.scope.trim();
    if (scope.isNotEmpty && !ReplaceRuleStore.scopeMatches(scope, bookKey, title)) {
      skipped.add(rule.id);
      continue;
    }
    final String exclude = rule.excludeScope.trim();
    if (exclude.isNotEmpty && ReplaceRuleStore.scopeMatches(exclude, bookKey, title)) {
      skipped.add(rule.id);
      continue;
    }
    if (!rule.isRegex) {
      current = current.replaceAll(rule.pattern, rule.replacement);
      effective.add(rule.id);
      continue;
    }
    final String? replaced = await _runRegexReplacement(
      current,
      rule.pattern,
      rule.replacement,
      timeoutMs: timeoutMs,
    );
    if (replaced == null) {
      // 超时或执行报错：本条跳过，用原文继续后续规则。
      skipped.add(rule.id);
      continue;
    }
    current = replaced;
    effective.add(rule.id);
  }
  return ReplaceResult(text: current, effectiveIds: effective, skipped: skipped);
}

/// 在独立 isolate 里执行正则替换；超时或报错返回 `null`。
///
/// Dart 的 `String.replaceAll` 不会展开替换串里的分组引用（`$1`、`${2}` 原样输出），
/// 这里按开源阅读的口径补上：逐个匹配、按分组重建替换结果。
Future<String?> _runRegexReplacement(
  String text,
  String pattern,
  String replacement, {
  required int timeoutMs,
}) {
  final Future<String?> result;
  try {
    result = Isolate.run<String?>(() {
      final RegExp regexp = RegExp(pattern);
      final Iterable<RegExpMatch> matches = regexp.allMatches(text);
      final StringBuffer output = StringBuffer();
      int cursor = 0;
      for (final RegExpMatch match in matches) {
        output.write(text.substring(cursor, match.start));
        output.write(_expandGroups(match, replacement));
        cursor = match.end;
      }
      output.write(text.substring(cursor));
      return output.toString();
    });
  } catch (_) {
    return Future<String?>.value(null);
  }
  return result.timeout(Duration(milliseconds: timeoutMs), onTimeout: () => null);
}

/// 把替换串里的 `$1` / `${2}` 展开成第 1 / 第 2 个分组内容。
///
/// 越界或不存在的分组展开为空串；`$$` 展开成字面 `$`；其余 `$` 原样保留。
String _expandGroups(RegExpMatch match, String replacement) {
  if (!replacement.contains(r'$')) return replacement;
  final StringBuffer out = StringBuffer();
  final int length = replacement.length;
  int i = 0;
  while (i < length) {
    final String ch = replacement[i];
    if (ch != r'$') {
      out.write(ch);
      i++;
      continue;
    }
    final int next = i + 1;
    if (next >= length) {
      out.write(r'$');
      break;
    }
    if (replacement[next] == r'$') {
      out.write(r'$');
      i += 2;
      continue;
    }
    final int end = replacement[next] == '{' ? replacement.indexOf('}', next + 1) : -1;
    if (end > 0) {
      final String name = replacement.substring(next + 1, end);
      final int group = int.tryParse(name) ?? 0;
      out.write(_groupText(match, group));
      i = end + 1;
      continue;
    }
    final int group = int.tryParse(replacement[next]) ?? 0;
    out.write(_groupText(match, group));
    i += 2;
  }
  return out.toString();
}

String _groupText(RegExpMatch match, int group) {
  // Dart 的 `groupCount` 从 1 数起，所以分组号最大就是 groupCount。
  if (group < 0 || group > match.groupCount) return '';
  return match.group(group) ?? '';
}