import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show Clipboard, ClipboardData;
import 'package:shared_preferences/shared_preferences.dart';

import '../reader/replace_rules.dart';

/// 文字替换规则管理页。
///
/// 列表（启用开关 / 编辑 / 删除 / 上移下移）+ 新增 / 编辑对话框
/// （查找、替换为、正则开关、作用范围、排除范围、作用于标题 / 正文）+ 导入导出 JSON。
/// 规则存在 `SharedPreferences` 的 `reader_replace_rules` 键里，
/// 由阅读页在显示正文时执行（见 [ReplaceRule] 文件头注释）。
class ReplaceRulesScreen extends StatefulWidget {
  const ReplaceRulesScreen({super.key, this.initialScope = ''});

  /// 从阅读页的「替换」入口进来时带上当前书的书身份（bookKey）：
  /// 新增规则的作用范围默认填成它，做到「仅本书生效」。
  final String initialScope;

  @override
  State<ReplaceRulesScreen> createState() => _ReplaceRulesScreenState();
}

class _ReplaceRulesScreenState extends State<ReplaceRulesScreen> {
  ReplaceRuleStore? _store;

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    if (!mounted) return;
    setState(() => _store = ReplaceRuleStore.load(prefs));
  }

  Future<void> _save(ReplaceRuleStore store) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await store.persist(prefs);
    if (mounted) setState(() => _store = store);
  }

  void _snack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  String _newId() => 'r${DateTime.now().millisecondsSinceEpoch}';

  /// 一键插入常见广告屏蔽规则（v3.12 AC2）。
  ///
  /// 4 条预设正则（查找 → 替换为空），已有同名（备注名）规则时跳过不重复。
  /// 插入后保留 `order` 追加在现有规则之后。
  static const List<({String name, String pattern})> kAdBlockPresets =
      <({String name, String pattern})>[
    (name: '本章未完，请点击下一页继续阅读', pattern: r'本章未完[，,]?\s*请?点击下一页继续阅读'),
    (name: '天才一秒记住 / 首发域名行', pattern: r'(天才一秒记住|请记住本书首发域名)[^\n]*'),
    (name: '手机用户请浏览/访问行', pattern: r'手机用户请(浏览|访问)[^\n]*'),
    (name: '网址行', pattern: r'(https?://|www\.)\S+'),
  ];

  Future<void> _addAdBlockPresets() async {
    final ReplaceRuleStore current = _store ??
        const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    final Set<String> existingNames = <String>{
      for (final ReplaceRule rule in current.rules) rule.name.trim(),
    };
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules);
    int added = 0;
    for (final ({String name, String pattern}) preset in kAdBlockPresets) {
      if (existingNames.contains(preset.name)) continue;
      rules.add(ReplaceRule(
        // _newId() 只精确到毫秒，连续插入 4 条会撞 id（同 ms），拼上序号保证唯一。
        id: '${_newId()}_$added',
        name: preset.name,
        pattern: preset.pattern,
        replacement: '',
        isRegex: true,
        scopeTitle: false,
        scopeContent: true,
        enabled: true,
        order: rules.length,
      ));
      existingNames.add(preset.name);
      added++;
    }
    if (added == 0) {
      _snack('广告屏蔽规则已经加过了');
      return;
    }
    await _save(ReplaceRuleStore(enabled: current.enabled, rules: rules));
    _snack('已添加 $added 条广告屏蔽规则');
  }

  /// 新增 / 编辑对话框；返回 `null` 表示用户取消。
  Future<ReplaceRule?> _editDialog(BuildContext context, {ReplaceRule? existing}) {
    return showDialog<ReplaceRule>(
      context: context,
      builder: (BuildContext ctx) => _RuleFormDialog(
        title: existing == null ? '新增替换规则' : '编辑替换规则',
        initial: existing,
        nextId: _newId(),
        initialScope: existing == null ? widget.initialScope.trim() : '',
      ),
    );
  }

  Future<void> _onAdd() async {
    final ReplaceRule? rule = await _editDialog(context);
    if (rule == null || !mounted) return;
    final ReplaceRuleStore current = _store ??
        const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules)
      ..add(rule.copyWith(order: current.rules.length));
    await _save(ReplaceRuleStore(enabled: current.enabled, rules: rules));
    _snack('已新增规则');
  }

  Future<void> _onEdit(int index) async {
    final ReplaceRuleStore? current = _store;
    if (current == null) return;
    final ReplaceRule old = current.rules[index];
    final ReplaceRule? edited = await _editDialog(context, existing: old);
    if (edited == null || !mounted) return;
    // id 与 order 保留原值：编辑不改身份、不改执行顺序。
    final ReplaceRule kept = ReplaceRule(
      id: old.id,
      name: edited.name,
      pattern: edited.pattern,
      replacement: edited.replacement,
      isRegex: edited.isRegex,
      scope: edited.scope,
      excludeScope: edited.excludeScope,
      scopeTitle: edited.scopeTitle,
      scopeContent: edited.scopeContent,
      enabled: old.enabled,
      order: old.order,
    );
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules);
    rules[index] = kept;
    await _save(ReplaceRuleStore(enabled: current.enabled, rules: rules));
    _snack('已保存');
  }

  Future<void> _onDelete(int index) async {
    final ReplaceRuleStore? current = _store;
    if (current == null) return;
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules);
    rules.removeAt(index);
    final List<ReplaceRule> renumbered = <ReplaceRule>[
      for (int i = 0; i < rules.length; i++) rules[i].copyWith(order: i),
    ];
    await _save(ReplaceRuleStore(enabled: current.enabled, rules: renumbered));
  }

  void _move(int index, int delta) {
    final ReplaceRuleStore? current = _store;
    if (current == null) return;
    final int target = index + delta;
    if (target < 0 || target >= current.rules.length) return;
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules);
    final ReplaceRule moved = rules.removeAt(index);
    rules.insert(target, moved);
    final List<ReplaceRule> renumbered = <ReplaceRule>[
      for (int i = 0; i < rules.length; i++) rules[i].copyWith(order: i),
    ];
    _save(ReplaceRuleStore(enabled: current.enabled, rules: renumbered));
  }

  void _toggleEnabled(int index) {
    final ReplaceRuleStore? current = _store;
    if (current == null) return;
    final List<ReplaceRule> rules = List<ReplaceRule>.of(current.rules);
    rules[index] = rules[index].copyWith(enabled: !rules[index].enabled);
    _save(ReplaceRuleStore(enabled: current.enabled, rules: rules));
  }

  void _toggleAll(bool value) {
    final ReplaceRuleStore? current = _store;
    if (current == null) return;
    _save(ReplaceRuleStore(enabled: value, rules: current.rules));
  }

  /// 导入：把 JSON 粘进对话框再确认，解析失败给中文提示。
  Future<void> _import() async {
    final TextEditingController ctrl = TextEditingController();
    final String? pasted = await showDialog<String>(
      context: context,
      builder: (BuildContext ctx) => AlertDialog(
        title: const Text('导入替换规则'),
        content: SizedBox(
          width: double.maxFinite,
          child: TextField(
            controller: ctrl,
            maxLines: 8,
            style: const TextStyle(fontSize: 12, height: 1.4),
            decoration: const InputDecoration(
              hintText: '把要导入的 JSON 粘贴到这里',
              isDense: true,
              border: OutlineInputBorder(),
            ),
          ),
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(ctx).pop(),
            child: const Text('取消'),
          ),
          FilledButton(
            key: const ValueKey<String>('确认导入'),
            onPressed: () => Navigator.of(ctx).pop(ctrl.text),
            child: const Text('导入'),
          ),
        ],
      ),
    );
    if (pasted == null || !mounted) return;
    final ReplaceRuleStore? imported = ReplaceRuleStore.importJson(pasted.trim());
    if (imported == null) {
      _snack('导入失败：粘贴的内容不是有效的规则 JSON');
      return;
    }
    await _save(imported);
    _snack('已导入 ${imported.rules.length} 条规则');
  }

  /// 导出：JSON 复制到剪贴板。
  Future<void> _export() async {
    final ReplaceRuleStore current = _store ??
        const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    await Clipboard.setData(ClipboardData(text: current.exportJson()));
    _snack('已复制 JSON，去粘贴或分享给别人');
  }

  @override
  Widget build(BuildContext context) {
    final ReplaceRuleStore? store = _store;
    return Scaffold(
      appBar: AppBar(
        title: const Text('文字替换'),
        actions: <Widget>[
          IconButton(
            key: const ValueKey<String>('导入规则'),
            icon: const Icon(Icons.file_download_outlined),
            tooltip: '导入规则',
            onPressed: _import,
          ),
          IconButton(
            key: const ValueKey<String>('导出规则'),
            icon: const Icon(Icons.file_upload_outlined),
            tooltip: '导出规则',
            onPressed: _export,
          ),
        ],
      ),
      floatingActionButton: store == null
          ? null
          : FilledButton.tonalIcon(
              key: const ValueKey<String>('新增规则'),
              onPressed: _onAdd,
              icon: const Icon(Icons.add),
              label: const Text('新增规则'),
            ),
      body: store == null
          ? const Center(child: Text('加载中…'))
          : ListView(
              padding: const EdgeInsets.fromLTRB(12, 8, 12, 96),
              children: <Widget>[
                _masterSwitchTile(store),
                const SizedBox(height: 10),
                // v3.12 AC2：一键插入常见广告屏蔽规则（可编辑、可单独关闭）。
                FilledButton.tonalIcon(
                  key: const ValueKey<String>('添加广告屏蔽规则'),
                  onPressed: _addAdBlockPresets,
                  icon: const Icon(Icons.block, size: 18),
                  label: const Text('添加广告屏蔽规则'),
                ),
                const SizedBox(height: 12),
                _rulesCard(store),
                const SizedBox(height: 12),
                Text(
                  '规则会把「查找」的内容换成「替换为」，对 App 自带的阅读器和开源阅读都生效。'
                  '作用范围留空对所有书生效；填了书名、书链接或本地文件路径就只对这些书生效（书名不用带后缀）。'
                  '${widget.initialScope.trim().isEmpty ? '' : '从阅读页进来时，新增规则的作用范围会默认填成当前这本书（仅本书生效）。'}'
                  '改完规则回到阅读页会自动按新规则重新排版。\n'
                  '开源阅读打开本地书（EPUB / TXT）前会先把书转成纯文字（去掉排版标签、换行变空格、符号还原），'
                  '所以按书里实际看到的文字填「查找」即可，不要带 HTML 标签或 &nbsp; 这类写法；匹配区分大小写。',
                  style: TextStyle(
                    fontSize: 11,
                    color: Theme.of(context).colorScheme.onSurfaceVariant,
                    height: 1.6,
                  ),
                ),
              ],
            ),
    );
  }

  Widget _masterSwitchTile(ReplaceRuleStore store) {
    return Card(
      child: SwitchListTile(
        secondary: const Icon(Icons.text_fields),
        title: const Text('启用文字替换', style: TextStyle(fontSize: 14)),
        // 不在这里塞副标题：SwitchListTile 的高度固定，两行会溢出。
        // 说明文案放在页面底部。
        value: store.enabled,
        onChanged: _toggleAll,
      ),
    );
  }

  Widget _rulesCard(ReplaceRuleStore store) {
    if (store.rules.isEmpty) {
      return Card(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              const Text('还没有替换规则', style: TextStyle(fontSize: 14)),
              const SizedBox(height: 6),
              Text(
                '点右下角「新增规则」，把书里的广告行、乱码符号之类去掉。',
                style: TextStyle(
                  fontSize: 12,
                  color: Theme.of(context).colorScheme.onSurfaceVariant,
                  height: 1.5,
                ),
              ),
            ],
          ),
        ),
      );
    }
    return Card(
      child: Column(
        children: <Widget>[
          for (int i = 0; i < store.rules.length; i++) _ruleTile(store, i, store.rules[i]),
        ],
      ),
    );
  }

  Widget _ruleTile(ReplaceRuleStore store, int index, ReplaceRule rule) {
    final String label = rule.name.trim().isEmpty
        ? (rule.pattern.isEmpty ? '（空规则）' : rule.pattern)
        : rule.name.trim();
    final String scopeLabel = rule.scope.trim().isEmpty ? '全部书籍' : '仅 ${rule.scope.trim()}';
    // 不用 SwitchListTile：它高度固定，塞进序号 + 上下移 + 两行文字会溢出。
    // 这里自己排一版，高度随内容走。
    return Column(
      children: <Widget>[
        Padding(
          padding: const EdgeInsets.symmetric(horizontal: 14),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.center,
            children: <Widget>[
              Text('${index + 1}', style: const TextStyle(fontSize: 13)),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Text(label, style: const TextStyle(fontSize: 14)),
                    const SizedBox(height: 2),
                    Text(
                      '${rule.isRegex ? '正则' : '普通文字'} · $scopeLabel'
                          '${rule.scopeTitle ? ' · 标题' : ''}${rule.scopeContent ? ' · 正文' : ''}',
                      style: TextStyle(
                          fontSize: 11,
                          color: Theme.of(context).colorScheme.onSurfaceVariant),
                    ),
                  ],
                ),
              ),
              const SizedBox(width: 4),
              IconButton(
                key: ValueKey<String>('上移$index'),
                icon: const Icon(Icons.arrow_upward, size: 18),
                tooltip: '上移',
                visualDensity: VisualDensity.compact,
                onPressed: index == 0 ? null : () => _move(index, -1),
              ),
              IconButton(
                key: ValueKey<String>('下移$index'),
                icon: const Icon(Icons.arrow_downward, size: 18),
                tooltip: '下移',
                visualDensity: VisualDensity.compact,
                onPressed: index == store.rules.length - 1 ? null : () => _move(index, 1),
              ),
              Switch(
                value: rule.enabled,
                onChanged: (bool value) => setState(() => _toggleEnabled(index)),
              ),
            ],
          ),
        ),
        Padding(
          padding: const EdgeInsets.fromLTRB(16, 0, 8, 4),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: <Widget>[
              TextButton.icon(
                key: ValueKey<String>('编辑$index'),
                onPressed: () => _onEdit(index),
                icon: const Icon(Icons.edit_outlined, size: 16),
                label: const Text('编辑', style: TextStyle(fontSize: 12)),
              ),
              TextButton.icon(
                key: ValueKey<String>('删除$index'),
                onPressed: () => _onDelete(index),
                icon: const Icon(Icons.delete_outline, size: 16),
                label: const Text('删除', style: TextStyle(fontSize: 12)),
              ),
            ],
          ),
        ),
        Divider(
          height: 1,
          color: Theme.of(context).dividerColor,
        ),
      ],
    );
  }
}

/// 新增 / 编辑规则的表单对话框。
///
/// 自带一份表单状态，保存前跑 [validateReplaceRule]：
/// 查找为空、正则写错、含 Dart 不支持的后行断言都会给出中文提示并禁止保存。
class _RuleFormDialog extends StatefulWidget {
  const _RuleFormDialog({
    required this.title,
    this.initial,
    required this.nextId,
    this.initialScope = '',
  });

  final String title;
  final ReplaceRule? initial;
  final String nextId;

  /// 新增规则时「作用范围」的默认值（从阅读页进来时是当前书的 bookKey）。
  final String initialScope;

  @override
  State<_RuleFormDialog> createState() => _RuleFormDialogState();
}

class _RuleFormDialogState extends State<_RuleFormDialog> {
  late final TextEditingController _nameCtrl =
      TextEditingController(text: widget.initial?.name ?? '');
  late final TextEditingController _patternCtrl =
      TextEditingController(text: widget.initial?.pattern ?? '');
  late final TextEditingController _replacementCtrl =
      TextEditingController(text: widget.initial?.replacement ?? '');
  late final TextEditingController _scopeCtrl =
      TextEditingController(text: widget.initial?.scope ?? widget.initialScope);
  late final TextEditingController _excludeCtrl =
      TextEditingController(text: widget.initial?.excludeScope ?? '');
  late bool _isRegex = widget.initial?.isRegex ?? false;
  late bool _scopeTitle = widget.initial?.scopeTitle ?? false;
  late bool _scopeContent = widget.initial?.scopeContent ?? true;

  @override
  void dispose() {
    _nameCtrl.dispose();
    _patternCtrl.dispose();
    _replacementCtrl.dispose();
    _scopeCtrl.dispose();
    _excludeCtrl.dispose();
    super.dispose();
  }

  ReplaceRule get _draft => ReplaceRule(
        id: widget.initial?.id ?? widget.nextId,
        name: _nameCtrl.text.trim(),
        pattern: _patternCtrl.text,
        replacement: _replacementCtrl.text,
        isRegex: _isRegex,
        scope: _scopeCtrl.text.trim(),
        excludeScope: _excludeCtrl.text.trim(),
        scopeTitle: _scopeTitle,
        scopeContent: _scopeContent,
        enabled: widget.initial?.enabled ?? true,
        order: widget.initial?.order ?? 0,
      );

  String? get _error {
    if (_patternCtrl.text.trim().isEmpty) return '查找内容不能为空。';
    final ReplaceRuleValidation result = validateReplaceRule(_draft);
    return result.ok ? null : result.message;
  }

  void _set<T>(T Function() update) => setState(update);

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text(widget.title),
      content: SizedBox(
        width: double.maxFinite,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              TextField(
                controller: _nameCtrl,
                decoration: const InputDecoration(
                  labelText: '备注名（便于识别，可不填）',
                  isDense: true,
                  border: OutlineInputBorder(),
                ),
                onChanged: (_) => _set(() {}),
              ),
              const SizedBox(height: 10),
              TextField(
                controller: _patternCtrl,
                decoration: InputDecoration(
                  labelText: _isRegex ? '查找（正则）' : '查找（普通文字）',
                  isDense: true,
                  border: OutlineInputBorder(),
                ),
                onChanged: (_) => _set(() {}),
              ),
              const SizedBox(height: 10),
              TextField(
                controller: _replacementCtrl,
                decoration: const InputDecoration(
                  labelText: '替换为',
                  isDense: true,
                  border: OutlineInputBorder(),
                ),
              ),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                dense: true,
                controlAffinity: ListTileControlAffinity.leading,
                title: const Text('按正则匹配', style: TextStyle(fontSize: 13)),
                subtitle: const Text('关掉就是普通文字', style: TextStyle(fontSize: 11)),
                value: _isRegex,
                onChanged: (bool? value) => _set(() => _isRegex = value ?? _isRegex),
              ),
              const SizedBox(height: 8),
              TextField(
                controller: _scopeCtrl,
                decoration: const InputDecoration(
                  labelText: '作用范围',
                  hintText: '留空 = 全部书籍；填书名 / 书链接 / 本地文件路径 = 仅这些书',
                  isDense: true,
                  border: OutlineInputBorder(),
                ),
              ),
              const SizedBox(height: 10),
              TextField(
                controller: _excludeCtrl,
                decoration: const InputDecoration(
                  labelText: '排除范围（命中就不替换）',
                  isDense: true,
                  border: OutlineInputBorder(),
                ),
              ),
              const SizedBox(height: 12),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                dense: true,
                controlAffinity: ListTileControlAffinity.leading,
                title: const Text('作用于目录标题', style: TextStyle(fontSize: 13)),
                value: _scopeTitle,
                onChanged: (bool? value) => _set(() => _scopeTitle = value ?? _scopeTitle),
              ),
              CheckboxListTile(
                contentPadding: EdgeInsets.zero,
                dense: true,
                controlAffinity: ListTileControlAffinity.leading,
                title: const Text('作用于正文', style: TextStyle(fontSize: 13)),
                value: _scopeContent,
                onChanged: (bool? value) => _set(() => _scopeContent = value ?? _scopeContent),
              ),
              if (_error != null) ...<Widget>[
                const SizedBox(height: 8),
                Text(
                  _error!,
                  style: const TextStyle(fontSize: 12, color: Color(0xFFC62828)),
                ),
              ],
              ...replaceRuleHints(_draft).map((String hint) => Padding(
                    padding: const EdgeInsets.only(top: 8),
                    child: Text(
                      hint,
                      style: const TextStyle(
                        fontSize: 12,
                        color: Color(0xFFB26A00),
                        height: 1.4,
                      ),
                    ),
                  )),
            ],
          ),
        ),
      ),
      actions: <Widget>[
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('取消'),
        ),
        FilledButton(
          key: const ValueKey<String>('保存规则'),
          onPressed: _error == null
              ? () => Navigator.of(context).pop(_draft)
              : null,
          child: const Text('保存'),
        ),
      ],
    );
  }
}