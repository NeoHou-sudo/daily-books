import 'package:flutter/services.dart';

/// 开源阅读（Legado）桥接通道：`dailybooks/legado`。
///
/// 本地书打开走开源阅读的原生阅读器（排版 / 目录 / 字号 / 翻页 / 简繁都是它自带的），
/// 返回时把进度读回来写进我们自己的书架库。
///
/// [available] 为 false 时（非 Android 或通道未注册），调用方应当回退到自带阅读器。
class LegadoBridge {
  const LegadoBridge([MethodChannel? channel])
      : _channel = channel ?? const MethodChannel('dailybooks/legado');

  final MethodChannel _channel;

  /// 打开本地书。
  ///
  /// [path] 必须是可读的绝对路径（调用方先把文件拷进 App 私有目录）。
  /// [progressPercent] 是我们书架里已有的 0~1 进度，带过去让开源阅读从对应章节开始。
  /// [readerConfig] 是 App 的阅读设置（v3.13：`fontPath` / `textSize` / `lineHeight` / `pageTurn` /
  /// `textColor` / `backgroundColor` / `ttsRate` / `ttsEngine`），只传有值的项。
  /// [replaceRules] 是本机「文字替换」里适用于这本书的规则（v3.12 AC1）；
  /// 非空时随 MethodChannel 一起传给开源阅读（它在 Kotlin 侧写入规则表并打开净化），
  /// 为空时不传、只清掉旧规则（见 Kotlin 侧 `syncReplaceRules`）。
  ///
  /// 返回 null 表示成功，否则返回失败原因（中文，可直接展示）。
  Future<String?> openBook({
    required String path,
    required String fileName,
    String title = '',
    String author = '',
    double progressPercent = 0,
    List<Map<String, dynamic>>? replaceRules,
    Map<String, dynamic>? readerConfig,
  }) async {
    final Map<String, Object> args = <String, Object>{
      'path': path,
      'fileName': fileName,
      'title': title,
      'author': author,
      'progressPercent': progressPercent,
    };
    if (replaceRules != null && replaceRules.isNotEmpty) {
      args['replaceRules'] = replaceRules;
    }
    // v3.13：App 的阅读设置（字号 / 行距 / 翻页 / 主题色 / 听书语速 / 自定义字体路径）一起带过去。
    if (readerConfig != null) {
      for (final MapEntry<String, dynamic> e in readerConfig.entries) {
        if (e.value != null) args[e.key] = e.value as Object;
      }
    }
    final dynamic res = await _channel.invokeMethod('openBook', args);
    return res == null ? null : res.toString();
  }

  /// v3.13：读开源阅读里这本书的累计阅读时长（毫秒）。
  /// 返回 `{readTimeMs, lastRead, bookName, author}`；查不到返回 null。
  Future<Map<String, Object>?> getReadTime(String bookUrl) async {
    final dynamic res = await _channel.invokeMethod('getReadTime', <String, Object>{
      'bookUrl': bookUrl,
    });
    if (res is Map) return Map<String, Object>.from(res);
    return null;
  }

  /// v3.13：读开源阅读当前选的字体（`{path, exists}`；空串 = 系统默认）。
  Future<Map<String, Object>?> getFont() async {
    final dynamic res = await _channel.invokeMethod('getFont');
    if (res is Map) return Map<String, Object>.from(res);
    return null;
  }

  /// v3.13：开源阅读有没有开「手动净化规则」（开了会盖掉 App 的替换设置）。
  Future<bool> getReplaceMode() async {
    final dynamic res = await _channel.invokeMethod('getReplaceMode');
    return res == true;
  }

  /// v3.14：读开源阅读当前的阅读样式（字号 / 行距 / 翻页 / 颜色 / 字体 / 听书语速）。
  Future<Map<String, Object>?> getReaderStyle() async {
    final dynamic res = await _channel.invokeMethod('getReaderStyle');
    if (res is Map) return Map<String, Object>.from(res);
    return null;
  }

  /// v3.14：设置开源阅读的「手动净化规则」开关（App 弹窗里用户点「关闭并继续」时用）。
  Future<bool> setReplaceMode(bool enabled) async {
    final dynamic res = await _channel.invokeMethod('setReplaceMode', <String, Object>{
      'enabled': enabled,
    });
    return res == true;
  }

  /// 读回阅读进度。行不存在时返回 null。
  ///
  /// 字段：`durChapterIndex` / `durChapterPos` / `durChapterTitle` /
  /// `durChapterTime` / `totalChapterNum`。
  Future<Map<String, Object>?> getProgress(String bookUrl) async {
    final dynamic res = await _channel.invokeMethod('getProgress', <String, Object>{
      'bookUrl': bookUrl,
    });
    if (res is Map) return Map<String, Object>.from(res);
    return null;
  }

  /// 把进度写回开源阅读那一行 Book。
  Future<bool> setProgress({
    required String bookUrl,
    int durChapterIndex = 0,
    int durChapterPos = 0,
  }) async {
    final dynamic res = await _channel.invokeMethod('setProgress', <String, Object>{
      'bookUrl': bookUrl,
      'durChapterIndex': durChapterIndex,
      'durChapterPos': durChapterPos,
    });
    return res == true;
  }
}

/// 开源阅读口径的阅读进度百分比（0~1）。
///
/// 与 Kotlin 侧 `readProgressPct`（复刻 `BookExtensions.kt:480` 的 `readProgress()`）
/// 同一口径：未读（index==0 且 pos==0）返回 null；`total <= 1` 返回 1.0；
/// 否则 `index / (total - 1)`。
double? legadoProgressPercent(Map<String, Object> progress) {
  final int index = _int(progress['durChapterIndex']);
  final int pos = _int(progress['durChapterPos']);
  final int total = _int(progress['totalChapterNum']);
  if (index == 0 && pos == 0) return null;
  if (total <= 1) return 1.0;
  return ((index / (total - 1)).clamp(0.0, 1.0)).toDouble();
}

/// 开源阅读能解析的本地格式（TXT / EPUB / MOBI / AZW3 / AZW / PDF / UMD / ZIP）。
/// 压缩包走 libarchive 解压，所以 zip 也在内。
/// 后缀由桥接层的 `originName` 决定解析器，所以这里要和它能吃的后缀对上。
const Set<String> legadoFormats = <String>{
  'txt',
  'epub',
  'mobi',
  'azw3',
  'azw',
  'pdf',
  'umd',
  'zip',
};

/// 路由决策：这一本书该不该交给开源阅读。
///
/// 在线书（有书源 id + 书地址）走自带 Flutter 阅读器（AC7）；
/// 本地书（有文件 + 格式受支持 + 开关开着）走开源阅读。
/// 抽成纯函数，就是为了能单独测这条判定，不用起模拟器。
class LegadoRoute {
  const LegadoRoute({
    required this.online,
    required this.format,
    required this.filePath,
    required this.embedEnabled,
  });

  /// 是否在线书（`format == 'online'` 或有书源 id + 书地址）。
  final bool online;
  final String format;
  final String filePath;

  /// `reader.legado_embed` 开关（默认开）。
  final bool embedEnabled;

  /// 走开源阅读 = 本地书 + 格式受支持 + 开关开着。
  bool get useLegado =>
      !online && filePath.isNotEmpty && legadoFormats.contains(format) && embedEnabled;

  /// 走自带 Flutter 阅读器 = 在线书，或本地书但开关关了 / 格式不支持。
  bool get useBuiltInReader => !useLegado;
}

int _int(Object? raw) {
  if (raw is num) return raw.toInt();
  return 0;
}