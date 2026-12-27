/// 本地 EPUB / PDF 阅读视图：`webview_flutter` + 仓库自带的本地 JS 库，完全离线。
///
/// 设计：
/// - 把 `assets/reader/` 下的 `epub.min.js` / `jszip.min.js` / `pdf.min.mjs` /
///   `pdf.worker.min.mjs` 写入 App 私有目录（`<ApplicationSupport>/reader_web/`）；
/// - 把「最小 HTML + 书籍 base64」也写进同目录，用 `WebViewController.loadFile`
///   以 `file://` 加载，不经过网络；
/// - 页面通过 `JavaScriptChannel('ReaderBridge')` 把进度（CFI / 页码 / 百分比）回传给 Dart；
/// - Dart 侧通过 [EpubReaderViewState.nextPage] / [prevPage] 等调用页面里的 `window.Reader`。
///
/// 注意：
/// - PDF.js 4.x 的 `pdf.min.mjs` / `pdf.worker.min.mjs` 是 ES Module，在 `file://`
///   下直接引用会被 WebView 的 CORS 拦截，所以这里把两份源码以字符串内嵌进 HTML：
///   主库用 `Blob URL` + 动态 `import()`；worker 去掉尾部 `export{...}` 后用
///   **classic `Worker(blobUrl)`** 启动（实测 `file://` 下 classic worker 可用，
///   module worker 会被拦/挂起）。若 classic worker 创建/解析失败或超时，会自动
///   回退到主线程 fake worker；文件不是 PDF（缺少 `%PDF-` 头）会立即报错。
///   这需要 Android WebView 支持动态 import（Chrome 63+，绝大多数机型满足；
///   极老 WebView 会走 [errorText] 提示，需真机验证）。
/// - 书籍以 base64 内嵌在 HTML 里，超大文件（> 约 50MB）会占用较多内存，后续可改为
///   本地 HTTP / WebViewAssetLoader 方案；当前作为离线首版足够。
/// - 需要 `mobile/pubspec.yaml` 声明 `assets/reader/`，并加入依赖 `webview_flutter`
///   （本文件不改 pubspec，由 M1 合并）。
library;

import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:flutter/material.dart';
import 'package:flutter/services.dart' show rootBundle;
import 'package:path_provider/path_provider.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../theme/app_theme.dart';
import 'reader_theme.dart';
import 'replace_rules.dart';
import 'toc_sheet.dart';

/// 排版透传参数：`setTypography` 一次性把这些值推进 WebView（不重建页面）。
///
/// [alignment] 是 `'left'` / `'justify'`；[fontFamily] 为空表示沿用 EPUB 自带字体。
class EpubTypography {
  const EpubTypography({
    required this.fontSize,
    required this.lineHeight,
    this.paragraphSpacing = 0,
    this.fontWeight = ReaderFontWeight.normal,
    this.alignment = ReaderAlign.left,
    this.firstLineIndent = 0,
    this.fontFamily = '',
    this.paddingLeft = 0,
    this.paddingRight = 0,
    this.paddingTop = 0,
    this.paddingBottom = 0,
  });

  final double fontSize;
  final double lineHeight;
  final double paragraphSpacing;
  final ReaderFontWeight fontWeight;
  final ReaderAlign alignment;
  final int firstLineIndent;
  final String fontFamily;
  final double paddingLeft;
  final double paddingRight;
  final double paddingTop;
  final double paddingBottom;

  /// 转成传给 JS 的 JSON 对象字面量。
  Map<String, Object?> toJson() => <String, Object?>{
        'fontSize': fontSize,
        'lineHeight': lineHeight,
        'paragraphSpacing': paragraphSpacing,
        'fontWeight': fontWeight.id,
        'alignment': alignment.id,
        'firstLineIndent': firstLineIndent,
        'fontFamily': fontFamily,
        'paddingLeft': paddingLeft,
        'paddingRight': paddingRight,
        'paddingTop': paddingTop,
        'paddingBottom': paddingBottom,
      };
}

/// 阅读器回传的位置信息（EPUB 用 [locator] 存 CFI；PDF 用 [page] / [totalPages]）。
class ReaderLocation {
  const ReaderLocation({
    this.percent = 0,
    this.locator = '',
    this.page = 0,
    this.totalPages = 0,
  });

  /// 0.0–1.0 的阅读进度。
  final double percent;

  /// EPUB 的 CFI；PDF 为页码字符串。
  final String locator;

  /// 当前页（PDF 页码 / EPUB 定位序号）。
  final int page;

  /// 总页数（PDF 页数 / EPUB 定位总数）。
  final int totalPages;
}

/// 书内搜索的一个命中位置。
class ReaderSearchHit {
  const ReaderSearchHit({required this.index, required this.snippet});

  /// 关键词命中的字符偏移（EPUB 是章节内偏移，PDF 是页内偏移）。
  final int index;

  /// 命中位置前后各 20 字左右的片段（已去掉多余空白）。
  final String snippet;
}

/// 解析 `window.Reader.searchText` 返回的 JSON 数组成 [ReaderSearchHit] 列表。
///
/// 抽成纯函数便于单测；坏输入一律返回空列表，不抛异常。
List<ReaderSearchHit> parseSearchHits(String raw) {
  final String text = raw.trim();
  if (!text.startsWith('[')) return const <ReaderSearchHit>[];
  Object? decoded;
  try {
    decoded = jsonDecode(text);
  } catch (_) {
    return const <ReaderSearchHit>[];
  }
  if (decoded is! List) return const <ReaderSearchHit>[];
  final List<ReaderSearchHit> out = <ReaderSearchHit>[];
  for (final Object? item in decoded) {
    if (item is! Map) continue;
    final Object? indexRaw = item['index'];
    final int index = indexRaw is int
        ? indexRaw
        : (indexRaw is num
            ? indexRaw.toInt()
            : (indexRaw is String ? (int.tryParse(indexRaw) ?? -1) : -1));
    final String snippet = '${item['snippet'] ?? ''}'.trim();
    if (snippet.isEmpty) continue;
    out.add(ReaderSearchHit(index: index, snippet: snippet));
  }
  return out;
}

/// 解析 EPUB 目录（`window.Reader.getToc` 返回的 JSON 数组）成 [TocEntry] 列表。
///
/// 纯函数便于单测；坏输入一律返回空列表，不抛异常。
/// 每条形如 `{"index": 0, "title": "第一章", "cfi": "epubcfi(...)"}`。
List<TocEntry> parseTocEntries(String raw) {
  final String text = raw.trim();
  if (!text.startsWith('[')) return const <TocEntry>[];
  Object? decoded;
  try {
    decoded = jsonDecode(text);
  } catch (_) {
    return const <TocEntry>[];
  }
  if (decoded is! List) return const <TocEntry>[];
  final List<TocEntry> out = <TocEntry>[];
  int fallback = 0;
  for (final Object? item in decoded) {
    if (item is! Map) continue;
    final String title = '${item['title'] ?? ''}'.trim();
    if (title.isEmpty) continue;
    final Object? indexRaw = item['index'];
    final int index = indexRaw is int
        ? indexRaw
        : (indexRaw is num
            ? indexRaw.toInt()
            : (indexRaw is String ? (int.tryParse(indexRaw) ?? fallback) : fallback));
    final bool volume = item['volume'] == true || item['subitems'] is List;
    out.add(TocEntry(
      index: index >= 0 ? index : fallback,
      title: title,
      volume: volume,
      pageIndex: index,
    ));
    fallback = index + 1;
  }
  return out;
}

// ------------------------------------------------------------------ 资源准备

class _ReaderAssets {
  static const String _dirName = 'reader_web';

  static const List<String> vendorFiles = <String>[
    'epub.min.js',
    'jszip.min.js',
    'pdf.min.mjs',
    'pdf.worker.min.mjs',
  ];

  static Future<Directory> _dir() async {
    final Directory support = await getApplicationSupportDirectory();
    final Directory dir = Directory('${support.path}/$_dirName');
    if (!await dir.exists()) {
      await dir.create(recursive: true);
    }
    return dir;
  }

  /// 读取 `assets/reader/<name>` 的字节。
  static Future<Uint8List> readAsset(String name) async {
    final ByteData data = await rootBundle.load('assets/reader/$name');
    return data.buffer.asUint8List(data.offsetInBytes, data.lengthInBytes);
  }

  /// 确保四个 vendor 文件已落在 App 私有目录（大小一致就跳过，减少重复 IO）。
  static Future<void> syncVendorFiles() async {
    final Directory dir = await _dir();
    for (final String name in vendorFiles) {
      final File target = File('${dir.path}/$name');
      final Uint8List bytes = await readAsset(name);
      bool needsWrite = true;
      if (await target.exists()) {
        try {
          needsWrite = (await target.length()) != bytes.length;
        } catch (_) {
          needsWrite = true;
        }
      }
      if (needsWrite) {
        await target.writeAsBytes(bytes, flush: true);
      }
    }
  }

  /// 写入 HTML 文件并返回绝对路径。
  static Future<String> writeHtml(String fileName, String html) async {
    final Directory dir = await _dir();
    final File file = File('${dir.path}/$fileName');
    await file.writeAsString(html, flush: true);
    return file.path;
  }
}

double _toDouble(Object? value) {
  if (value is num) return value.toDouble();
  if (value is String) return double.tryParse(value) ?? 0.0;
  return 0;
}

int _toInt(Object? value) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value) ?? 0;
  return 0;
}

Object? _tryJsonDecode(String text) {
  try {
    return jsonDecode(text);
  } catch (_) {
    return null;
  }
}

/// PDF.js 的 worker 是 ES Module（尾部 `export{...}`）；在 `file://` 页面里
/// module worker 会被 CORS 拦截/挂起，而 **classic Worker（无 type:module）可以正常跑**。
/// 这里去掉尾部 export，让 worker 能作为 classic 脚本启动；原始 module 源码仍保留，
/// 供主线程 fake worker 回退时 `import()` 使用。
String _classicWorkerSource(String moduleSource) {
  return moduleSource.replaceFirst(RegExp(r'\s*export\s*\{[^}]*\}\s*;?\s*$'), '');
}

/// 把字符串写成可安全嵌入 HTML `<script>` 的 JS 字面量（转义 `<` 与行分隔符）。
String _jsString(String value) {
  return jsonEncode(value)
      .replaceAll('<', '\\u003c')
      .replaceAll('\u2028', '\\u2028')
      .replaceAll('\u2029', '\\u2029');
}

// ------------------------------------------------------------------ 文字替换（取文）

/// 对「取出来的文字」（PDF 当前页文本）执行文字替换。
///
/// [rulesJson] 与 `replace_rules.dart` 的导出格式一致（`{ enabled, rules: [...] }`）；
/// [isTitle] 为真时只看「作用于目录标题」的规则，否则看「作用于正文」的规则。
/// PDF 画面不替换（方案 Q5）：只作用于 [PdfReaderViewState.currentText] 返回的文本。
/// 规则为空 / 总开关关着 / JSON 损坏时原样返回，不抛异常。
Future<String> applyReplaceRulesToText(
  String text,
  String rulesJson, {
  required String bookKey,
  bool isTitle = false,
}) async {
  if (text.isEmpty || rulesJson.isEmpty) return text;
  final ReplaceRuleStore store = ReplaceRuleStore.fromJson(rulesJson);
  if (!store.hasActiveRules) return text;
  try {
    final ReplaceResult result = await applyReplaceRules(
      text,
      store.rules,
      bookKey: bookKey,
      isTitle: isTitle,
    );
    return result.text;
  } catch (_) {
    return text;
  }
}

/// 生成「给 EPUB 页面下发文字替换规则」的 JS 脚本。
///
/// 页面还没 ready（`window.Reader` 还没挂上）时先把规则存进 `window.__pendingReplaceRules`，
/// 等页面准备好后再补发。抽成纯函数：单测可以拿假实现当「灌 JS」的出口，验证假 JS 调用。
String epubSetReplaceRulesScript(String rulesJson, {String bookKey = ''}) {
  return '(function (rulesJson, bookKey) {'
      ' if (window.Reader && window.Reader.setReplaceRules) {'
      ' window.Reader.setReplaceRules(rulesJson, bookKey);'
      ' } else { window.__pendingReplaceRules = [rulesJson, bookKey]; }'
      '})(${jsonEncode(rulesJson)}, ${jsonEncode(bookKey)})';
}

/// 把文字替换规则下发到 EPUB 页面（[runJs] 是「往 WebView 灌 JS」的出口）。
Future<void> sendEpubReplaceRules(
  String rulesJson, {
  String bookKey = '',
  required Future<void> Function(String script) runJs,
}) {
  return runJs(epubSetReplaceRulesScript(rulesJson, bookKey: bookKey));
}

// ------------------------------------------------------------------ EPUB

/// EPUB 阅读视图（EPUB.js）。
///
/// [initialCfi] 为空时从头开始；[onProgress] 在翻页 / 加载完成时回调。
/// 通过 `GlobalKey<EpubReaderViewState>` 可调用 [EpubReaderViewState.nextPage] /
/// [prevPage] / [goToCfi]，或直接拿到 [EpubReaderViewState.controller]。
class EpubReaderView extends StatefulWidget {
  const EpubReaderView({
    super.key,
    required this.fileBytes,
    this.initialCfi = '',
    this.onProgress,
    this.onError,
    this.backgroundColorHex = '#F4EFE4',
    this.foregroundColorHex = '#25322A',
    this.fontSize = 18,
    this.lineHeight = 1.8,
    this.replaceRulesJson = '',
    this.bookKey = '',
  });

  final Uint8List fileBytes;
  final String initialCfi;

  /// 首次打开时内嵌进页面的文字替换规则 JSON（与 `replace_rules.dart` 导出一致）。
  /// 规则变更用 [EpubReaderViewState.setReplaceRules] 下发，不重建 WebView。
  final String replaceRulesJson;

  /// 书身份（bookKey）：规则的「仅本书生效」按它匹配。
  final String bookKey;
  final ValueChanged<ReaderLocation>? onProgress;
  final ValueChanged<String>? onError;
  final String backgroundColorHex;
  final String foregroundColorHex;

  /// EPUB 正文字号（px），通过 epub.js themes 应用到文档。
  final double fontSize;

  /// EPUB 行高（无单位倍数），通过 epub.js themes 应用到文档。
  final double lineHeight;

  @override
  State<EpubReaderView> createState() => EpubReaderViewState();
}

class EpubReaderViewState extends State<EpubReaderView> {
  WebViewController? _controller;
  bool _loading = true;
  String _error = '';
  int _token = 0;

  /// 页面当前已经生效的规则签名（内嵌进 HTML 或上次 [setReplaceRules] 下发的那份）。
  String _appliedReplaceSignature = '';

  String get _replaceSignature => '${widget.bookKey}\u0000${widget.replaceRulesJson}';

  /// 底层 [WebViewController]；加载失败时为 `null`。
  WebViewController? get controller => _controller;

  /// 当前是否正在初始化。
  bool get isLoading => _loading;

  /// 失败提示（空串表示正常）。
  String get errorText => _error;

  @override
  void initState() {
    super.initState();
    // 首屏 HTML 里已经内嵌了 widget.replaceRulesJson，这一份就是「已生效」。
    _appliedReplaceSignature = _replaceSignature;
    _prepare();
  }

  @override
  void didUpdateWidget(covariant EpubReaderView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.fileBytes, widget.fileBytes)) {
      setState(() {
        _loading = true;
        _error = '';
      });
      _prepare();
    }
  }

  /// 下发文字替换规则（[rulesJson] 与 `replace_rules.dart` 的导出格式一致）。
  ///
  /// 页面在每个 section 的文本节点上做替换（标题用「作用于目录标题」的规则，正文用
  /// 「作用于正文」的规则）；规则变更后按新规则重算并重载当前位置（当前 CFI）。
  /// 与首屏内嵌的那份相同就跳过，避免每次重建都白重载一次。
  Future<void> setReplaceRules(String rulesJson, {String bookKey = ''}) async {
    final String signature = '$bookKey\u0000$rulesJson';
    if (signature == _appliedReplaceSignature) return;
    _appliedReplaceSignature = signature;
    // 页面还没 ready（window.Reader 还没挂上）时先存起来，页面准备好后再补发。
    await sendEpubReplaceRules(rulesJson, bookKey: bookKey, runJs: _runJs);
  }

  /// 下一页。
  Future<void> nextPage() async {
    await _runJs('window.Reader && window.Reader.next && window.Reader.next()');
  }

  /// 上一页。
  Future<void> prevPage() async {
    await _runJs('window.Reader && window.Reader.prev && window.Reader.prev()');
  }

  /// 按方向翻一页（`1` = 下一页，`-1` = 上一页）：翻页按钮与滑动都走这里。
  Future<void> turnPage(int delta) async {
    if (delta >= 0) {
      await nextPage();
    } else {
      await prevPage();
    }
  }

  /// 跳到指定 CFI。
  Future<void> goToCfi(String cfi) async {
    await _runJs('window.Reader && window.Reader.goTo && window.Reader.goTo(${jsonEncode(cfi)})');
  }

  /// 动态调整 EPUB 排版（字号 / 行距 + 字体族 / 页边距 / 段距 / 对齐 / 首行缩进 / 字重），
  /// 设置变更时即时调用，**不重建整个 WebView**。
  Future<void> setTypography(EpubTypography typography) async {
    await _runJs(
      'window.Reader && window.Reader.setTypography && '
      'window.Reader.setTypography(${jsonEncode(typography.toJson())})',
    );
  }

  /// 旧签名保留：只改字号与行高。
  Future<void> setTypographySimple(double fontSize, double lineHeight) async {
    await _runJs(
      'window.Reader && window.Reader.setTypography && '
      'window.Reader.setTypography($fontSize, $lineHeight)',
    );
  }

  /// EPUB 目录：用 `book.locations` / spine（epub.js 的 `book.navigation.toc`）生成。
  /// 取不到时返回空列表（界面显示「目录为空」）。
  Future<List<TocEntry>> loadTocEntries() async {
    final WebViewController? web = _controller;
    if (web == null) return const <TocEntry>[];
    try {
      final Object? raw = await web.runJavaScriptReturningResult(
        'JSON.stringify(window.Reader && window.Reader.getToc ? window.Reader.getToc() : [])',
      );
      final String text = raw is String ? raw : (raw == null ? '' : '$raw');
      return parseTocEntries(text);
    } catch (_) {
      return const <TocEntry>[];
    }
  }

  /// 取当前展示章节的纯文本（听书 / 书内搜索用）；取不到时返回空串。
  Future<String> currentText() async {
    final WebViewController? web = _controller;
    if (web == null) return '';
    try {
      final Object? result = await web.runJavaScriptReturningResult(
        'window.Reader && window.Reader.getText ? window.Reader.getText() : ""',
      );
      return result is String ? result : (result == null ? '' : '$result');
    } catch (_) {
      return '';
    }
  }

  /// 在当前章节里搜关键词，返回命中位置列表（最多 20 条）。
  Future<List<ReaderSearchHit>> searchText(String keyword) async {
    final WebViewController? web = _controller;
    if (web == null) return const <ReaderSearchHit>[];
    try {
      final Object? raw = await web.runJavaScriptReturningResult(
        'JSON.stringify(window.Reader && window.Reader.searchText ? '
        'window.Reader.searchText(${jsonEncode(keyword)}) : [])',
      );
      final String text = raw is String ? raw : (raw == null ? '' : '$raw');
      return parseSearchHits(text);
    } catch (_) {
      return const <ReaderSearchHit>[];
    }
  }

  Future<void> _runJs(String script) async {
    final WebViewController? web = _controller;
    if (web == null) return;
    try {
      await web.runJavaScript(script);
    } catch (_) {
      // 页面还没 ready 时忽略，不影响用户继续操作。
    }
  }

  /// 听书高亮：在当前节里找 [text] 对应的文字，给它包一层强调色。
  ///
  /// 找不到（跨页 / 跨节 / 渲染还没跟上）时降级为整节强调，并返回 false
  /// 让调用方提示一次；[accentColorHex] 是强调色（`#RRGGBB`）。
  /// 暂停 / 停止 / 手动翻页时传 [text] 为空串即可清除高亮。
  Future<bool> highlightParagraph(String text, {String accentColorHex = '#1A5FB4'}) async {
    final WebViewController? web = _controller;
    if (web == null) return false;
    final String keyword = text.trim();
    final String script = keyword.isEmpty
        ? 'window.Reader && window.Reader.clearHighlight && window.Reader.clearHighlight();'
        : 'window.Reader && window.Reader.highlightParagraph && '
            'window.Reader.highlightParagraph(${jsonEncode(keyword)}, ${jsonEncode(accentColorHex)})';
    try {
      final Object? raw = await web.runJavaScriptReturningResult(script);
      return raw is bool ? raw : (raw is String ? raw == 'true' : false);
    } catch (_) {
      return false;
    }
  }

  Future<void> _prepare() async {
    final int token = ++_token;
    // 重开 / 重试时 HTML 会按当前 widget 的规则重新内嵌，签名跟着重置。
    _appliedReplaceSignature = _replaceSignature;
    try {
      await _ReaderAssets.syncVendorFiles();
      if (!mounted || token != _token) return;

      final String html = _buildHtml();
      final String htmlPath = await _ReaderAssets.writeHtml('epub_reader.html', html);
      if (!mounted || token != _token) return;

      final WebViewController web = WebViewController()
        ..setJavaScriptMode(JavaScriptMode.unrestricted)
        ..addJavaScriptChannel('ReaderBridge', onMessageReceived: _onMessage)
        ..setNavigationDelegate(
          NavigationDelegate(
            onPageFinished: (String url) {
              if (mounted && token == _token && _loading) {
                setState(() => _loading = false);
              }
            },
            onWebResourceError: (WebResourceError error) {
              if (!mounted || token != _token) return;
              // 电子书里的图片/字体等子资源加载失败很常见，只处理主文档失败，避免误弹错误页。
              if (error.isForMainFrame == false) return;
              final String message = '页面资源加载失败：${error.description}';
              setState(() {
                _loading = false;
                _error = message;
              });
              widget.onError?.call(message);
            },
          ),
        );
      _controller = web;
      await web.loadFile(htmlPath);
      if (!mounted || token != _token) return;
      setState(() => _loading = false);
    } catch (error) {
      if (!mounted || token != _token) return;
      final String message = 'EPUB 阅读器资源加载失败：$error';
      setState(() {
        _loading = false;
        _error = message;
      });
      widget.onError?.call(message);
    }
  }

  void _onMessage(JavaScriptMessage message) {
    final Object? decoded = _tryJsonDecode(message.message);
    if (decoded is! Map) return;
    final String type = '${decoded['type'] ?? ''}';
    if (type == 'progress') {
      final double percent = _toDouble(decoded['percent']).clamp(0.0, 1.0).toDouble();
      widget.onProgress?.call(ReaderLocation(
        percent: percent,
        locator: '${decoded['cfi'] ?? ''}',
        page: _toInt(decoded['page']),
        totalPages: _toInt(decoded['totalPages']),
      ));
    } else if (type == 'ready') {
      if (mounted && _error.isNotEmpty) {
        setState(() => _error = '');
      }
    } else if (type == 'error') {
      final String msg = '${decoded['message'] ?? '未知错误'}';
      final String full = 'EPUB 打开失败：$msg';
      if (mounted) {
        setState(() {
          _loading = false;
          _error = full;
        });
      }
      widget.onError?.call(full);
    }
  }

  String _buildHtml() {
    final String base64 = base64Encode(widget.fileBytes);
    return _epubTemplate
        .replaceAll('__BG__', widget.backgroundColorHex)
        .replaceAll('__FG__', widget.foregroundColorHex)
        .replaceAll('__B64__', _jsString(base64))
        .replaceAll('__INITIAL_CFI__', _jsString(widget.initialCfi))
        .replaceAll('__FONT_SIZE__', widget.fontSize > 0 ? widget.fontSize.toStringAsFixed(1) : '18.0')
        .replaceAll('__LINE_HEIGHT__', widget.lineHeight > 0 ? widget.lineHeight.toStringAsFixed(2) : '1.80')
        .replaceAll('__REPLACE_RULES__', _jsString(widget.replaceRulesJson))
        .replaceAll('__REPLACE_BOOK_KEY__', _jsString(widget.bookKey));
  }

  @override
  Widget build(BuildContext context) {
    final WebViewController? web = _controller;
    return Stack(
      children: <Widget>[
        if (web != null)
          Positioned.fill(child: WebViewWidget(controller: web)),
        if (_loading || _error.isNotEmpty)
          Positioned.fill(
            child: Container(
              color: kPaper,
              alignment: Alignment.center,
              padding: const EdgeInsets.symmetric(horizontal: 24),
              child: _loading
                  ? Column(
                      mainAxisSize: MainAxisSize.min,
                      children: <Widget>[
                        CircularProgressIndicator(color: kPrimary),
                        SizedBox(height: 12),
                        Text('正在打开 EPUB…', style: TextStyle(fontSize: 13, color: kMuted)),
                      ],
                    )
                  : Column(
                      mainAxisSize: MainAxisSize.min,
                      children: <Widget>[
                        const Icon(Icons.error_outline, size: 32, color: kDanger),
                        const SizedBox(height: 10),
                        Text(
                          _error,
                          textAlign: TextAlign.center,
                          style: const TextStyle(fontSize: 13, color: kDanger, height: 1.5),
                        ),
                        const SizedBox(height: 12),
                        OutlinedButton(
                          onPressed: () {
                            setState(() {
                              _loading = true;
                              _error = '';
                            });
                            _prepare();
                          },
                          child: const Text('重试'),
                        ),
                      ],
                    ),
            ),
          ),
      ],
    );
  }
}

const String _epubTemplate = r'''<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
<title>EPUB 阅读</title>
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; background: __BG__; overflow: hidden; }
  #viewer { width: 100vw; height: 100vh; }
  #msg {
    position: fixed; left: 0; right: 0; top: 42%;
    padding: 0 24px; text-align: center;
    color: __FG__; font: 14px/1.6 sans-serif; white-space: pre-wrap;
  }
</style>
</head>
<body>
<div id="msg">正在打开 EPUB…</div>
<div id="viewer"></div>
<script src="./jszip.min.js"></script>
<script src="./epub.min.js"></script>
<script>
(function () {
  var bridge = window.ReaderBridge;
  function send(obj) {
    try { if (bridge && bridge.postMessage) bridge.postMessage(JSON.stringify(obj)); } catch (e) {}
  }
  function showMsg(text) {
    var el = document.getElementById('msg');
    if (el) { el.style.display = 'block'; el.textContent = text; }
  }
  function hideMsg() {
    var el = document.getElementById('msg');
    if (el) { el.style.display = 'none'; }
  }
  function fail(err) {
    var msg = (err && (err.message || err)) ? String(err.message || err) : '未知错误';
    showMsg('EPUB 打开失败：' + msg);
    send({ type: 'error', message: msg });
  }
  window.onerror = function (msg, src, line, col, err) {
    fail(err || msg);
  };
  function base64ToArrayBuffer(b64) {
    var bin = atob(b64);
    var len = bin.length;
    var bytes = new Uint8Array(len);
    for (var i = 0; i < len; i++) bytes[i] = bin.charCodeAt(i);
    return bytes.buffer;
  }
  try {
    if (!window.ePub) throw new Error('epub.min.js 未加载（请确认 assets/reader 已打包）');
    var initialCfi = __INITIAL_CFI__ || '';
    var bytes = base64ToArrayBuffer(__B64__);
    var book = window.ePub(bytes);
    var rendition = null;
    var currentCfi = '';
    var locationsReady = false;
    var spineLength = 0;

    // ------------------------------------------------------------ 文字替换（v3.6 AC10）
    // 规则 JSON 与 replace_rules.dart 的导出一致：{ enabled, rules: [...] }。
    var replaceStore = { enabled: true, rules: [] };
    var replaceBookKey = __REPLACE_BOOK_KEY__ || '';
    function loadReplaceStore(raw) {
      try {
        var data = (typeof raw === 'string') ? JSON.parse(raw) : raw;
        if (!data || typeof data !== 'object') return { enabled: true, rules: [] };
        var list = [];
        if (Object.prototype.toString.call(data.rules) === '[object Array]') {
          for (var i = 0; i < data.rules.length; i++) {
            var r = data.rules[i];
            if (r && typeof r === 'object' && r.id) list.push(r);
          }
        }
        return { enabled: data.enabled !== false, rules: list };
      } catch (e) {
        return { enabled: true, rules: [] };
      }
    }
    // 对一段文字按规则替换；isTitle 为真时只看「作用于目录标题」的规则，
    // 否则看「作用于正文」的规则（与 applyReplaceRules 同一口径）。
    function replaceText(text, isTitle) {
      if (!text || !replaceStore.enabled || !replaceStore.rules.length) return text;
      var rules = replaceStore.rules.slice().sort(function (a, b) {
        return (Number(a.order) || 0) - (Number(b.order) || 0);
      });
      var out = text;
      for (var i = 0; i < rules.length; i++) {
        var rule = rules[i];
        if (rule.enabled === false) continue;
        var pattern = rule.pattern == null ? '' : String(rule.pattern);
        if (!pattern) continue;
        var inScope = isTitle ? !!rule.scopeTitle : (rule.scopeContent !== false);
        if (!inScope) continue;
        var scope = rule.scope == null ? '' : String(rule.scope).trim();
        if (scope && replaceBookKey.indexOf(scope) < 0) continue;
        var exclude = rule.excludeScope == null ? '' : String(rule.excludeScope).trim();
        if (exclude && replaceBookKey.indexOf(exclude) >= 0) continue;
        var replacement = rule.replacement == null ? '' : String(rule.replacement);
        try {
          if (rule.isRegex) {
            out = out.replace(new RegExp(pattern, 'g'), replacement);
          } else if (out.indexOf(pattern) >= 0) {
            out = out.split(pattern).join(replacement);
          }
        } catch (e) {}
      }
      return out;
    }
    // 把一节里的文本节点按规则替换：标题（h1–h6 / title）走标题规则，其余走正文规则。
    // 原文记在节点上，规则变了能按原文重算（不会越换越长）。
    function applyReplaceToDocument(doc) {
      try {
        var body = doc && doc.body;
        if (!body) return;
        var walker = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT, null);
        var nodes = [];
        var node;
        while ((node = walker.nextNode())) nodes.push(node);
        for (var i = 0; i < nodes.length; i++) {
          var n = nodes[i];
          var parent = n.parentNode;
          var tag = parent && parent.nodeName ? String(parent.nodeName).toLowerCase() : '';
          var isTitle = tag === 'h1' || tag === 'h2' || tag === 'h3' || tag === 'h4' ||
              tag === 'h5' || tag === 'h6' || tag === 'title';
          if (typeof n.__replaceRaw !== 'string') n.__replaceRaw = String(n.nodeValue || '');
          var replaced = replaceText(n.__replaceRaw, isTitle);
          if (replaced !== n.nodeValue) n.nodeValue = replaced;
        }
      } catch (e) {}
    }
    function applyReplaceToAll() {
      if (!rendition) return;
      try {
        var contents = rendition.getContents();
        if (!contents || !contents.length) return;
        for (var i = 0; i < contents.length; i++) {
          var doc = contents[i] && contents[i].document;
          if (doc) applyReplaceToDocument(doc);
        }
      } catch (e) {}
    }
    replaceStore = loadReplaceStore(__REPLACE_RULES__ || '');

    function emitProgress(location) {
      if (!location || !location.start) return;
      currentCfi = location.start.cfi || currentCfi;
      var percent = 0;
      var page = 0;
      var total = 0;
      if (locationsReady && currentCfi) {
        try { percent = book.locations.percentageFromCfi(currentCfi) || 0; } catch (e) {}
        try { page = book.locations.locationFromCfi(currentCfi) || 0; } catch (e) {}
        try { total = book.locations.length() || 0; } catch (e) {}
      } else {
        try {
          if (spineLength > 0) {
            var idx = (location.start.index || 0);
            percent = Math.max(0, Math.min(1, idx / spineLength));
            page = idx;
            total = spineLength;
          }
        } catch (e) {}
      }
      send({ type: 'progress', cfi: currentCfi, percent: percent, page: page, totalPages: total });
    }

    // 清除当前节里的听书高亮：还原强调色（回到主题前景色）。
    function clearHighlights() {
      if (!rendition) return;
      var contents = rendition.getContents();
      if (!contents || !contents.length) return;
      var doc = contents[0].document;
      var body = doc && doc.body;
      if (!body) return;
      var marks = body.querySelectorAll('[data-tts-mark]');
      for (var i = 0; i < marks.length; i++) {
        var el = marks[i];
        var parent = el.parentNode;
        if (!parent) continue;
        // 把 span 拆开还原成原文本节点，避免残留嵌套。
        while (el.firstChild) parent.insertBefore(el.firstChild, el);
        parent.removeChild(el);
      }
      body.removeAttribute('data-tts-highlight');
      body.style.color = '';
    }

    book.ready.then(function () {
      try { spineLength = (book.spine && book.spine.length) ? book.spine.length : 0; } catch (e) {}
      rendition = book.renderTo('viewer', {
        width: '100%',
        height: '100%',
        flow: 'paginated',
        spread: 'none'
      });
      try {
        rendition.themes.fontSize(__FONT_SIZE__ + 'px');
        rendition.themes.override('line-height', String(__LINE_HEIGHT__));
        rendition.themes.override('color', '__FG__', true);
        rendition.themes.override('background', '__BG__', true);
      } catch (e) {}
      rendition.on('relocated', function (location) {
        emitProgress(location);
      });
      // 每个 section 渲染前做文字替换（epub.js 的内容钩子）。
      try {
        rendition.hooks.content.register(function (contents) {
          if (!contents || !contents.document) return;
          applyReplaceToDocument(contents.document);
        });
      } catch (e) {}
      var first = initialCfi ? rendition.display(initialCfi) : rendition.display();
      first.catch(function () {
        // 旧 CFI 失效（例如文件被替换）时退回到开头，避免整本书打不开。
        return rendition.display();
      }).then(function () {
        hideMsg();
        send({ type: 'ready', cfi: currentCfi });
      }).catch(fail);
      // 生成定位表，供进度条与百分比使用；失败不影响翻页。
      book.locations.generate(1024).then(function () {
        locationsReady = true;
        if (currentCfi) {
          emitProgress({ start: { cfi: currentCfi } });
        }
      }).catch(function () {});
      window.Reader = {
        next: function () { return rendition ? rendition.next() : null; },
        prev: function () { return rendition ? rendition.prev() : null; },
        goTo: function (cfi) { return rendition ? rendition.display(cfi) : null; },
        setTypography: function (cfg) {
          try {
            if (!rendition) return;
            // 兼容两种调用：老的 (fontSize, lineHeight) 与新的对象参数。
            var c = (cfg && typeof cfg === 'object') ? cfg : { fontSize: cfg, lineHeight: arguments[1] };
            if (typeof c.fontSize === 'number') rendition.themes.fontSize(c.fontSize + 'px');
            if (c.lineHeight) rendition.themes.override('line-height', String(c.lineHeight));
            if (c.fontFamily) rendition.themes.override('font-family', c.fontFamily, true);
            if (c.fontWeight === 1) rendition.themes.override('font-weight', '700');
            else if (c.fontWeight === 2) rendition.themes.override('font-weight', '300');
            else rendition.themes.override('font-weight', '400');
            if (c.alignment) rendition.themes.override('text-align', c.alignment);
            if (typeof c.paragraphSpacing === 'number') {
              rendition.themes.override('margin-bottom', c.paragraphSpacing + 'px');
            }
            if (typeof c.firstLineIndent === 'number') {
              rendition.themes.override('text-indent', c.firstLineIndent + 'em', true);
            }
            if (typeof c.paddingLeft === 'number' || typeof c.paddingRight === 'number' ||
                typeof c.paddingTop === 'number' || typeof c.paddingBottom === 'number') {
              rendition.themes.override(
                'padding',
                (c.paddingTop || 0) + 'px ' + (c.paddingRight || 0) + 'px ' +
                  (c.paddingBottom || 0) + 'px ' + (c.paddingLeft || 0) + 'px'
              );
            }
          } catch (e) {}
        },
        // 下发文字替换规则（JSON 与 replace_rules.dart 的导出一致）。
        // 规则变了：按原文重算当前已加载的节，并重载当前位置（当前 CFI）。
        setReplaceRules: function (rulesJson, bookKey) {
          try {
            replaceStore = loadReplaceStore(rulesJson);
            if (typeof bookKey === 'string') replaceBookKey = bookKey;
            applyReplaceToAll();
            if (rendition) {
              var cfi = currentCfi || initialCfi || '';
              if (cfi) { rendition.display(cfi); } else { rendition.display(); }
            }
          } catch (e) {}
        },
        getCfi: function () { return currentCfi; },
        // EPUB 目录：用 book.navigation.toc（基于 spine / locations 生成），失败时按 spine 兜底。
        getToc: function () {
          var out = [];
          try {
            var nav = book.navigation && book.navigation.toc ? book.navigation.toc : [];
            var i = 0;
            function walk(list) {
              for (var k = 0; k < (list || []).length; k++) {
                var it = list[k];
                if (!it) continue;
                var title = String(it.label || it.title || '').trim();
                if (title) out.push({ index: i, title: title, cfi: String(it.href || it.target || '') });
                i++;
                if (it.subitems && it.subitems.length) walk(it.subitems);
              }
            }
            walk(nav);
          } catch (e) {}
          if (!out.length && spineLength > 0) {
            for (var s = 0; s < spineLength; s++) out.push({ index: s, title: '第 ' + (s + 1) + ' 节' });
          }
          return out;
        },
        // 取当前展示章节的纯文本（听书 / 书内搜索用）。
        getText: function () {
          try {
            if (!rendition) return '';
            var contents = rendition.getContents();
            if (!contents || !contents.length) return '';
            var doc = contents[0].document;
            if (!doc || !doc.body) return '';
            return String(doc.body.innerText || doc.body.textContent || '');
          } catch (e) { return ''; }
        },
        // 听书高亮：在当前节里找关键词对应的文字，包一层强调色；
        // 找不到时降级为整节强调并返回 false（调用方提示一次）。
        highlightParagraph: function (text, accent) {
          try {
            if (!rendition) return false;
            var color = accent || '#1A5FB4';
            // 先清掉上一次的高亮（照开源阅读：换段时先清除旧高亮）。
            clearHighlights();
            var contents = rendition.getContents();
            if (!contents || !contents.length) return false;
            var doc = contents[0].document;
            var body = doc && doc.body;
            if (!body) return false;
            var needle = String(text).replace(/\s+/g, '').trim();
            if (!needle) return false;
            var walker = doc.createTreeWalker(body, NodeFilter.SHOW_TEXT, null);
            var node = null;
            var found = null;
            while ((node = walker.nextNode())) {
              var raw = String(node.nodeValue || '');
              if (!raw) continue;
              var compact = raw.replace(/\s+/g, '');
              if (compact.indexOf(needle) >= 0) { found = node; break; }
            }
            if (!found) {
              // 降级：整节强调（跨页 / 跨节定位失败时至少有个提示）。
              try {
                body.setAttribute('data-tts-highlight', color);
                body.style.color = color;
              } catch (e) {}
              return false;
            }
            // 在文本节点上找 needle 的位置（按压缩后的下标映射回原文）。
            var rawValue = String(found.nodeValue || '');
            var compact = rawValue.replace(/\s+/g, '');
            var idx = compact.indexOf(needle);
            var range = doc.createRange();
            // 用压缩下标逐字符映射回原文下标。
            var mappedStart = 0, mappedEnd = 0, walked = 0;
            for (var p = 0; p < rawValue.length && walked < compact.length; p++) {
              var ch = rawValue.charAt(p);
              if (!/\s/.test(ch)) {
                if (walked === idx) mappedStart = p;
                if (walked === idx + needle.length) mappedEnd = p;
                walked++;
              }
            }
            if (mappedEnd === 0) mappedEnd = mappedStart + needle.length;
            range.setStart(found, mappedStart);
            range.setEnd(found, mappedEnd);
            var mark = doc.createElement('span');
            mark.setAttribute('style', 'color:' + color);
            mark.setAttribute('data-tts-mark', '1');
            range.surroundContents(mark);
            return true;
          } catch (e) {
            // surroundContents 在跨元素边界会抛错：降级为整节强调。
            try {
              if (rendition) {
                var c = rendition.getContents();
                if (c && c.length && c[0].document && c[0].document.body) {
                  c[0].document.body.style.color = accent || '#1A5FB4';
                }
              }
            } catch (e2) {}
            return false;
          }
        },
        // 清除听书高亮（暂停 / 停止 / 手动翻页时调用）。
        clearHighlight: function () {
          try {
            clearHighlights();
          } catch (e) {}
        },
        // 在当前章节里找关键词，返回 [{index, snippet}]，最多 20 条。
        searchText: function (keyword) {
          var out = [];
          try {
            if (!rendition || !keyword) return out;
            var contents = rendition.getContents();
            if (!contents || !contents.length) return out;
            var doc = contents[0].document;
            var body = doc && doc.body;
            if (!body) return out;
            var text = String(body.innerText || body.textContent || '');
            var needle = String(keyword).toLowerCase();
            var lower = text.toLowerCase();
            var from = 0;
            while (out.length < 20) {
              var pos = lower.indexOf(needle, from);
              if (pos < 0) break;
              var begin = Math.max(0, pos - 20);
              var end = Math.min(text.length, pos + needle.length + 20);
              var snippet = text.substring(begin, end).replace(/\s+/g, ' ');
              out.push({ index: pos, snippet: (begin > 0 ? '…' : '') + snippet + (end < text.length ? '…' : '') });
              from = pos + Math.max(1, needle.length);
            }
          } catch (e) {}
          return out;
        }
      };
      // 页面准备好之前就下发的规则（setReplaceRules 早于 ready）：这里补发。
      if (window.__pendingReplaceRules) {
        try {
          window.Reader.setReplaceRules(window.__pendingReplaceRules[0], window.__pendingReplaceRules[1]);
        } catch (e) {}
        window.__pendingReplaceRules = null;
      }
      // 点击左右两侧 25% 区域翻页（保持中间可选中文字）。
      document.addEventListener('click', function (ev) {
        var w = window.innerWidth || 0;
        if (!w || !rendition) return;
        if (ev.clientX < w * 0.25) { rendition.prev(); }
        else if (ev.clientX > w * 0.75) { rendition.next(); }
      });
    }).catch(fail);
  } catch (e) {
    fail(e);
  }
})();
</script>
</body>
</html>
''';

// ------------------------------------------------------------------ PDF

/// PDF 阅读视图（PDF.js 4.x）。
///
/// [initialPage] 从 1 开始；[onProgress] 在每次渲染完成后回调当前页码与总页数。
/// 通过 `GlobalKey<PdfReaderViewState>` 调用 [PdfReaderViewState.nextPage] /
/// [prevPage] / [goToPage]，或直接拿到 [PdfReaderViewState.controller]。
class PdfReaderView extends StatefulWidget {
  const PdfReaderView({
    super.key,
    required this.fileBytes,
    this.initialPage = 1,
    this.onProgress,
    this.onError,
    this.backgroundColorHex = '#F4EFE4',
    this.foregroundColorHex = '#25322A',
  });

  final Uint8List fileBytes;
  final int initialPage;
  final ValueChanged<ReaderLocation>? onProgress;
  final ValueChanged<String>? onError;
  final String backgroundColorHex;
  final String foregroundColorHex;

  @override
  State<PdfReaderView> createState() => PdfReaderViewState();
}

class PdfReaderViewState extends State<PdfReaderView> {
  WebViewController? _controller;
  bool _loading = true;
  String _error = '';
  int _token = 0;

  /// 文字替换规则 JSON（与 `replace_rules.dart` 导出一致）与书身份。
  /// PDF 画面不替换（方案 Q5）：只作用于 [currentText]（听书 / 书内搜索）取到的文字。
  String _replaceRulesJson = '';
  String _replaceBookKey = '';


  /// 底层 [WebViewController]；加载失败时为 `null`。
  WebViewController? get controller => _controller;

  bool get isLoading => _loading;

  String get errorText => _error;

  @override
  void initState() {
    super.initState();
    _prepare();
  }

  @override
  void didUpdateWidget(covariant PdfReaderView oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.fileBytes, widget.fileBytes)) {
      setState(() {
        _loading = true;
        _error = '';
      });
      _prepare();
    }
  }

  /// 下一页。
  Future<void> nextPage() async {
    await _runJs('window.Reader && window.Reader.next && window.Reader.next()');
  }

  /// 上一页。
  Future<void> prevPage() async {
    await _runJs('window.Reader && window.Reader.prev && window.Reader.prev()');
  }

  /// 跳到指定页码（从 1 开始，页面脚本会自动夹紧到合法范围）。
  Future<void> goToPage(int page) async {
    await _runJs('window.Reader && window.Reader.goTo && window.Reader.goTo($page)');
  }

  /// 按方向翻一页（`1` = 下一页，`-1` = 上一页）。
  Future<void> turnPage(int delta) async {
    if (delta >= 0) {
      await nextPage();
    } else {
      await prevPage();
    }
  }

  /// 设置文字替换规则（[rulesJson] 与 `replace_rules.dart` 的导出格式一致）。
  ///
  /// 只影响之后 [currentText] 返回的文字（听书 / 书内搜索），画面不替换。
  Future<void> setReplaceRules(String rulesJson, {String bookKey = ''}) async {
    _replaceRulesJson = rulesJson;
    _replaceBookKey = bookKey;
  }

  /// 取当前页的纯文本（听书 / 书内搜索用）；取不到时返回空串。
  ///
  /// 返回前按 [setReplaceRules] 下发的规则替换（画面不替换，方案 Q5）。
  ///
  /// PDF 的文本要走 worker 异步解析，所以 JS 侧把结果存进 `window.__pdfTextResult`
  /// 再返回一个标记；Dart 侧轮询读取，最多等 3 秒（`getText` 内部也有 3 秒超时）。
  Future<String> currentText() async {
    final WebViewController? web = _controller;
    if (web == null) return '';
    try {
      // 先置位「上一次的结果作废」，避免读到上一页的缓存文本。
      await web.runJavaScript('window.__pdfTextResult = null');
      await web.runJavaScript(
        'window.Reader && window.Reader.getText ? window.Reader.getText() : null',
      );
      for (int i = 0; i < 14; i++) {
        final Object? result = await web.runJavaScriptReturningResult(
          'window.__pdfTextResult',
        );
        if (result is String) {
          return await applyReplaceRulesToText(
            result,
            _replaceRulesJson,
            bookKey: _replaceBookKey,
          );
        }
        await Future<void>.delayed(const Duration(milliseconds: 250));
      }
    } catch (_) {
      // WebView 还没就绪 / 脚本出错：返回空串，调用方按「没取到文字」处理。
    }
    return '';
  }

  /// 在当前页里搜关键词，返回命中位置列表（最多 20 条）。
  ///
  /// 页文本要异步解析：先取 [currentText]（已按替换规则替换），再在 Dart 侧搜。
  Future<List<ReaderSearchHit>> searchText(String keyword) async {
    final String word = keyword.trim();
    if (word.isEmpty) return const <ReaderSearchHit>[];
    final String text = await currentText();
    if (text.isEmpty) return const <ReaderSearchHit>[];
    final List<BookSearchHit> hits = searchTextInBook(text, word, limit: 20);
    return <ReaderSearchHit>[
      for (final BookSearchHit hit in hits)
        ReaderSearchHit(index: hit.offset, snippet: hit.snippet),
    ];
  }

  Future<void> _runJs(String script) async {
    final WebViewController? web = _controller;
    if (web == null) return;
    try {
      await web.runJavaScript(script);
    } catch (_) {}
  }

  /// 听书高亮：在当前页里找 [text] 对应的文字，给它包一层强调色。
  ///
  /// 页文本要异步解析，所以结果是异步写进 `window.__pdfHighlightResult`，
  /// Dart 侧轮询读取（与 [currentText] 同一套取结果方式）。
  /// 找不到（跨页 / 渲染还没跟上）时降级为整页强调并返回 false；
  /// 暂停 / 停止 / 手动翻页时传空串即可清除高亮。
  Future<bool> highlightParagraph(String text, {String accentColorHex = '#1A5FB4'}) async {
    final WebViewController? web = _controller;
    if (web == null) return false;
    final String keyword = text.trim();
    if (keyword.isEmpty) {
      await _runJs(
        'window.Reader && window.Reader.clearHighlight && window.Reader.clearHighlight();',
      );
      return true;
    }
    try {
      await web.runJavaScript('window.__pdfHighlightResult = null');
      await web.runJavaScript(
        'window.Reader && window.Reader.highlightParagraph ? '
        'window.Reader.highlightParagraph(${jsonEncode(keyword)}, ${jsonEncode(accentColorHex)}) : null',
      );
      for (int i = 0; i < 10; i++) {
        final Object? raw = await web.runJavaScriptReturningResult('window.__pdfHighlightResult');
        if (raw is bool) return raw;
        if (raw is String && (raw == 'true' || raw == 'false')) return raw == 'true';
        await Future<void>.delayed(const Duration(milliseconds: 250));
      }
    } catch (_) {
      // WebView 还没就绪 / 脚本出错：返回 false 由调用方提示一次。
    }
    return false;
  }

  Future<void> _prepare() async {
    final int token = ++_token;
    try {
      await _ReaderAssets.syncVendorFiles();
      if (!mounted || token != _token) return;

      final Uint8List pdfBytes = await _ReaderAssets.readAsset('pdf.min.mjs');
      final Uint8List workerBytes = await _ReaderAssets.readAsset('pdf.worker.min.mjs');
      if (!mounted || token != _token) return;

      final String html = _buildHtml(
        pdfSource: utf8.decode(pdfBytes, allowMalformed: true),
        workerSource: utf8.decode(workerBytes, allowMalformed: true),
      );
      final String htmlPath = await _ReaderAssets.writeHtml('pdf_reader.html', html);
      if (!mounted || token != _token) return;

      final WebViewController web = WebViewController()
        ..setJavaScriptMode(JavaScriptMode.unrestricted)
        ..addJavaScriptChannel('ReaderBridge', onMessageReceived: _onMessage)
        ..setNavigationDelegate(
          NavigationDelegate(
            onPageFinished: (String url) {
              if (mounted && token == _token && _loading) {
                // PDF 脚本是内嵌的，加载完成后由 JS 发 ready/progress 事件收尾。
                setState(() => _loading = false);
              }
            },
            onWebResourceError: (WebResourceError error) {
              if (!mounted || token != _token) return;
              // 电子书里的图片/字体等子资源加载失败很常见，只处理主文档失败，避免误弹错误页。
              if (error.isForMainFrame == false) return;
              final String message = '页面资源加载失败：${error.description}';
              setState(() {
                _loading = false;
                _error = message;
              });
              widget.onError?.call(message);
            },
          ),
        );
      _controller = web;
      await web.loadFile(htmlPath);
      if (!mounted || token != _token) return;
      setState(() => _loading = false);
    } catch (error) {
      if (!mounted || token != _token) return;
      final String message = 'PDF 阅读器资源加载失败：$error';
      setState(() {
        _loading = false;
        _error = message;
      });
      widget.onError?.call(message);
    }
  }

  void _onMessage(JavaScriptMessage message) {
    final Object? decoded = _tryJsonDecode(message.message);
    if (decoded is! Map) return;
    final String type = '${decoded['type'] ?? ''}';
    if (type == 'progress') {
      final int page = _toInt(decoded['page']);
      final int total = _toInt(decoded['totalPages']);
      final double percent = _toDouble(decoded['percent']).clamp(0.0, 1.0).toDouble();
      widget.onProgress?.call(ReaderLocation(
        percent: percent,
        locator: '$page',
        page: page,
        totalPages: total,
      ));
    } else if (type == 'ready') {
      if (mounted && _loading) {
        setState(() => _loading = false);
      }
      if (mounted && _error.isNotEmpty) {
        setState(() => _error = '');
      }
    } else if (type == 'error') {
      final String msg = '${decoded['message'] ?? '未知错误'}';
      final String full = 'PDF 打开失败：$msg';
      if (mounted) {
        setState(() {
          _loading = false;
          _error = full;
        });
      }
      widget.onError?.call(full);
    }
  }

  String _buildHtml({required String pdfSource, required String workerSource}) {
    final String base64 = base64Encode(widget.fileBytes);
    return _pdfTemplate
        .replaceAll('__BG__', widget.backgroundColorHex)
        .replaceAll('__FG__', widget.foregroundColorHex)
        .replaceAll('__PDF_SRC__', _jsString(pdfSource))
        .replaceAll('__WORKER_SRC__', _jsString(_classicWorkerSource(workerSource)))
        .replaceAll('__WORKER_MODULE_SRC__', _jsString(workerSource))
        .replaceAll('__B64__', _jsString(base64))
        .replaceAll('__INITIAL_PAGE__', '${widget.initialPage < 1 ? 1 : widget.initialPage}');
  }

  @override
  Widget build(BuildContext context) {
    final WebViewController? web = _controller;
    return Stack(
      children: <Widget>[
        if (web != null)
          Positioned.fill(child: WebViewWidget(controller: web)),
        if (_loading || _error.isNotEmpty)
          Positioned.fill(
            child: Container(
              color: const Color(0xFFF4EFE4),
              alignment: Alignment.center,
              padding: const EdgeInsets.symmetric(horizontal: 24),
              child: _error.isEmpty
                  ? Column(
                      mainAxisSize: MainAxisSize.min,
                      children: <Widget>[
                        CircularProgressIndicator(color: kPrimary),
                        SizedBox(height: 12),
                        Text('正在打开 PDF…', style: TextStyle(fontSize: 13, color: kMuted)),
                      ],
                    )
                  : Column(
                      mainAxisSize: MainAxisSize.min,
                      children: <Widget>[
                        const Icon(Icons.error_outline, size: 32, color: kDanger),
                        const SizedBox(height: 10),
                        Text(
                          _error,
                          textAlign: TextAlign.center,
                          style: const TextStyle(fontSize: 13, color: kDanger, height: 1.5),
                        ),
                        const SizedBox(height: 12),
                        OutlinedButton(
                          onPressed: () {
                            setState(() {
                              _loading = true;
                              _error = '';
                            });
                            _prepare();
                          },
                          child: const Text('重试'),
                        ),
                      ],
                    ),
            ),
          ),
      ],
    );
  }
}

const String _pdfTemplate = r'''<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
<title>PDF 阅读</title>
<style>
  html, body { margin: 0; padding: 0; width: 100%; height: 100%; background: __BG__; overflow: hidden; }
  #viewer {
    position: relative;
    width: 100vw; height: 100vh;
    display: flex; align-items: center; justify-content: center;
    background: __BG__;
  }
  #page { display: block; background: #fff; box-shadow: 0 1px 8px rgba(0, 0, 0, 0.16); }
  /* 听书高亮层：PDF 用 canvas 渲染，没有文本节点，
     所以把正在读的那一行用同样字体叠画在页面上方（只叠文字，不画底色）。 */
  #ttsLayer {
    position: absolute; left: 0; top: 0; width: 0; height: 0;
    pointer-events: none; z-index: 5; display: none;
    overflow: visible;
  }
  #ttsLayer span {
    position: absolute; display: inline-block;
    white-space: nowrap; font-family: sans-serif;
  }
  #msg {
    position: fixed; left: 0; right: 0; top: 42%;
    padding: 0 24px; text-align: center;
    color: __FG__; font: 14px/1.6 sans-serif; white-space: pre-wrap;
  }
</style>
</head>
<body>
<div id="msg">正在打开 PDF…</div>
<div id="viewer"><canvas id="page"></canvas><div id="ttsLayer"></div></div>
<script type="module">
function fail(err) {
  var msg = (err && (err.message || err)) ? String(err.message || err) : '未知错误';
  var el = document.getElementById('msg');
  if (el) { el.style.display = 'block'; el.textContent = 'PDF 打开失败：' + msg; }
  try {
    if (window.ReaderBridge && window.ReaderBridge.postMessage) {
      window.ReaderBridge.postMessage(JSON.stringify({ type: 'error', message: msg }));
    }
  } catch (e) {}
}
window.onerror = function (msg) { fail(msg); };
window.onunhandledrejection = function (ev) {
  fail(ev && ev.reason ? ev.reason : '未知异步错误');
};
(async function () {
  var PDF_SRC = __PDF_SRC__;
  var WORKER_SRC = __WORKER_SRC__;
  var WORKER_MODULE_SRC = __WORKER_MODULE_SRC__;
  var BOOK_B64 = __B64__;
  var INITIAL_PAGE = __INITIAL_PAGE__;

  var bridge = window.ReaderBridge;
  function send(obj) {
    try { if (bridge && bridge.postMessage) bridge.postMessage(JSON.stringify(obj)); } catch (e) {}
  }
  function showMsg(text) {
    var el = document.getElementById('msg');
    if (el) { el.style.display = 'block'; el.textContent = text; }
  }
  function hideMsg() {
    var el = document.getElementById('msg');
    if (el) { el.style.display = 'none'; }
  }
  function base64ToUint8Array(b64) {
    var bin = atob(b64);
    var len = bin.length;
    var bytes = new Uint8Array(len);
    for (var i = 0; i < len; i++) bytes[i] = bin.charCodeAt(i);
    return bytes;
  }

  var pdf = null;
  var totalPages = 0;
  var currentPage = INITIAL_PAGE;
  var rendering = false;
  var pendingPage = null;

  function emitProgress() {
    send({
      type: 'progress',
      page: currentPage,
      totalPages: totalPages,
      percent: totalPages > 0 ? currentPage / totalPages : 0,
      locator: String(currentPage)
    });
  }

  async function renderPage(pageNumber) {
    if (!pdf) return;
    var target = Math.min(Math.max(1, pageNumber | 0), totalPages);
    if (rendering) { pendingPage = target; return; }
    rendering = true;
    try {
      var page = await pdf.getPage(target);
      var canvas = document.getElementById('page');
      var ctx = canvas.getContext('2d');
      var base = page.getViewport({ scale: 1 });
      var vw = window.innerWidth || 360;
      var vh = window.innerHeight || 640;
      var scale = Math.min(vw / base.width, vh / base.height);
      var dpr = Math.min(window.devicePixelRatio || 1, 2);
      var viewport = page.getViewport({ scale: scale * dpr });
      canvas.width = Math.max(1, Math.floor(viewport.width));
      canvas.height = Math.max(1, Math.floor(viewport.height));
      canvas.style.width = Math.floor(base.width * scale) + 'px';
      canvas.style.height = Math.floor(base.height * scale) + 'px';
      await page.render({ canvasContext: ctx, viewport: viewport }).promise;
      currentPage = target;
      hideMsg();
      emitProgress();
    } catch (err) {
      fail(err);
    }
    rendering = false;
    if (pendingPage !== null) {
      var next = pendingPage;
      pendingPage = null;
      renderPage(next);
    }
  }

  window.Reader = {
    next: function () { if (pdf) renderPage(currentPage + 1); },
    prev: function () { if (pdf) renderPage(currentPage - 1); },
    goTo: function (page) { if (pdf) renderPage(page); },
    getPage: function () { return currentPage; },
    // 听书高亮：在当前页里找关键词，用 overlay 层把它叠画成强调色。
    // 页文本要异步取，结果异步写进 window.__pdfHighlightResult（与 getText 同一套）。
    highlightParagraph: function (text, accent) {
      if (!pdf || !text) { window.__pdfHighlightResult = false; return false; }
      var color = accent || '#1A5FB4';
      pdf.getPage(currentPage).then(function (page) {
        return page.getTextContent();
      }).then(function (content) {
        var canvas = document.getElementById('page');
        var ctx = canvas && canvas.getContext ? canvas.getContext('2d') : null;
        var layer = document.getElementById('ttsLayer');
        if (!layer) { window.__pdfHighlightResult = false; return; }
        // 先清空上一次的高亮。
        while (layer.firstChild) layer.removeChild(layer.firstChild);
        layer.style.display = 'none';
        var items = content.items || [];
        // 把页面坐标换算成屏幕像素：canvas 的 CSS 尺寸 / base 尺寸。
        var vp = page.getViewport({ scale: 1 });
        var scaleX = canvas ? (canvas.clientWidth / vp.width) : 1;
        var scaleY = canvas ? (canvas.clientHeight / vp.height) : 1;
        var vw = layer.parentNode ? layer.parentNode.clientWidth : 0;
        var vh = layer.parentNode ? layer.parentNode.clientHeight : 0;
        var canvasLeft = canvas ? canvas.offsetLeft : 0;
        var canvasTop = canvas ? canvas.offsetTop : 0;
        // 用 items 逐个拼出「压缩后的整页文本」与每个字符的屏幕位置。
        var chars = [];
        for (var i = 0; i < items.length; i++) {
          var it = items[i];
          if (!it || typeof it.str !== 'string') continue;
          var t = it.transform || [1, 0, 0, 1, 0, 0];
          var fontSize = Math.abs(t[3] || t[0] || 12);
          var x = t[4] * scaleX + canvasLeft;
          var y = (t[5] + fontSize * 0.86) * scaleY + canvasTop;
          var w = (it.width || 0) * scaleX;
          var step = w / Math.max(1, it.str.length);
          for (var k = 0; k < it.str.length; k++) {
            var ch = it.str.charAt(k);
            if (/^\s*$/.test(ch)) continue;
            chars.push({ ch: ch, x: x + step * k, y: y, fs: fontSize * scaleY });
          }
        }
        var needle = String(text).replace(/\s+/g, '');
        if (!needle) { window.__pdfHighlightResult = false; return; }
        var compact = '';
        for (var c = 0; c < chars.length; c++) compact += chars[c].ch;
        var idx = compact.indexOf(needle);
        if (idx < 0) {
          // 降级：整页强调（跨页 / 定位失败时给一次提示）。
          layer.innerHTML = '';
          var whole = document.createElement('div');
          whole.setAttribute('style', 'position:absolute;left:' + canvasLeft + 'px;top:' + canvasTop +
            'px;color:' + color + ';font:600 ' + (14 * scaleY) + 'px sans-serif;opacity:0.55;');
          whole.textContent = needle.slice(0, 24) + (needle.length > 24 ? '…' : '');
          layer.appendChild(whole);
          layer.style.display = 'block';
          window.__pdfHighlightResult = false;
          return;
        }
        // 把命中的连续字符按「屏幕 y 相近」分组成一行，逐行画一个 span。
        var groups = [];
        var cur = null;
        for (var m = idx; m < idx + needle.length && m < chars.length; m++) {
          var cl = chars[m];
          if (!cur || Math.abs(cl.y - cur.y) > cl.fs * 0.6) {
            cur = { x0: cl.x, x1: cl.x, y: cl.y, fs: cl.fs, text: '' };
            groups.push(cur);
          }
          cur.text += cl.ch;
          cur.x1 = Math.max(cur.x1, cl.x + cl.fs);
          cur.x0 = Math.min(cur.x0, cl.x);
        }
        for (var g = 0; g < groups.length; g++) {
          var grp = groups[g];
          var span = document.createElement('span');
          span.setAttribute('style', 'left:' + grp.x0 + 'px;top:' + (grp.y - grp.fs * 1.16) +
            'px;color:' + color + ';font:700 ' + grp.fs + 'px sans-serif;');
          span.textContent = grp.text;
          layer.appendChild(span);
        }
        layer.style.display = 'block';
        window.__pdfHighlightResult = true;
      }).catch(function () {
        window.__pdfHighlightResult = false;
      });
      return false;
    },
    // 清除听书高亮（暂停 / 停止 / 手动翻页时调用）。
    clearHighlight: function () {
      var layer = document.getElementById('ttsLayer');
      if (layer) {
        while (layer.firstChild) layer.removeChild(layer.firstChild);
        layer.style.display = 'none';
      }
      window.__pdfHighlightResult = true;
    },
    // 取当前页的纯文本（听书 / 书内搜索用）。
    getText: function () {
      if (!pdf) { window.__pdfTextResult = ''; return ''; }
      pdf.getPage(currentPage).then(function (page) {
        return page.getTextContent();
      }).then(function (content) {
        var parts = [];
        for (var i = 0; i < (content.items || []).length; i++) {
          var it = content.items[i];
          if (it && typeof it.str === 'string') parts.push(it.str);
        }
        window.__pdfTextResult = parts.join('\n');
      }).catch(function () {
        window.__pdfTextResult = '';
      });
      return '';
    },
    // 在当前页里找关键词，返回 [{index, snippet}]，最多 20 条。
    // 页文本要异步取，所以结果异步写进 window.__pdfSearchResult（JSON 字符串）。
    searchText: function (keyword) {
      if (!pdf || !keyword) { window.__pdfSearchResult = '[]'; return []; }
      pdf.getPage(currentPage).then(function (page) {
        return page.getTextContent();
      }).then(function (content) {
        var parts = [];
        for (var i = 0; i < (content.items || []).length; i++) {
          var it = content.items[i];
          if (it && typeof it.str === 'string') parts.push(it.str);
        }
        var result = parts.join('\n');
        var needle = String(keyword).toLowerCase();
        var lower = result.toLowerCase();
        var out = [];
        var from = 0;
        while (out.length < 20) {
          var pos = lower.indexOf(needle, from);
          if (pos < 0) break;
          var begin = Math.max(0, pos - 20);
          var end = Math.min(result.length, pos + needle.length + 20);
          var snippet = result.substring(begin, end).replace(/\s+/g, ' ');
          out.push({ index: pos, snippet: (begin > 0 ? '…' : '') + snippet + (end < result.length ? '…' : '') });
          from = pos + Math.max(1, needle.length);
        }
        window.__pdfSearchResult = JSON.stringify(out);
      }).catch(function () {
        window.__pdfSearchResult = '[]';
      });
      return [];
    }
  };

  try {
    // 先做文件头检查：不是 PDF 的非文件直接报错，不必等 worker 超时。
    var headBytes = base64ToUint8Array(BOOK_B64);
    var headText = '';
    for (var hi = 0; hi < Math.min(headBytes.length, 1024); hi++) {
      headText += String.fromCharCode(headBytes[hi]);
    }
    if (headText.indexOf('%PDF-') === -1) throw new Error('不是有效的 PDF 文件（缺少 %PDF- 文件头）');

    var pdfUrl = URL.createObjectURL(new Blob([PDF_SRC], { type: 'text/javascript' }));
    var pdfjsLib = await import(pdfUrl);
    var workerUrl = URL.createObjectURL(new Blob([WORKER_SRC], { type: 'application/javascript' }));
    var moduleWorkerUrl = URL.createObjectURL(new Blob([WORKER_MODULE_SRC], { type: 'text/javascript' }));
    var worker = null;
    var RealWorker = window.Worker;

    function withTimeout(promise, ms) {
      return new Promise(function (resolve, reject) {
        var done = false;
        var timer = setTimeout(function () {
          if (done) return;
          done = true;
          reject(new Error('解析超时'));
        }, ms);
        promise.then(function (value) {
          if (done) return;
          done = true;
          clearTimeout(timer);
          resolve(value);
        }, function (err) {
          if (done) return;
          done = true;
          clearTimeout(timer);
          reject(err);
        });
      });
    }

    function openDocument() {
      return pdfjsLib.getDocument({ data: base64ToUint8Array(BOOK_B64) });
    }

    function quietDestroy(task) {
      if (!task) return;
      try {
        var p = task.destroy();
        if (p && typeof p.catch === 'function') p.catch(function () {});
      } catch (e) {}
    }

    // 1) 优先在后台 module worker 里解析，不阻塞界面。
    if (typeof RealWorker === 'function') {
      var task1 = null;
      try {
        // classic worker（不能带 type:'module'），file:// 页面下才能稳定启动。
        worker = new RealWorker(workerUrl);
        pdfjsLib.GlobalWorkerOptions.workerPort = worker;
        task1 = openDocument();
        pdf = await withTimeout(task1.promise, 9000);
      } catch (workerErr) {
        quietDestroy(task1);
        if (worker) { try { worker.terminate(); } catch (e) {} }
        worker = null;
        try { pdfjsLib.GlobalWorkerOptions.workerPort = null; } catch (e) {}
        pdf = null;
      }
    }

    // 2) Worker 不可用 / 超时 / 旧 WebView 不支持 module worker 时，
    //    回退主线程 fake worker（LoopbackPort，不依赖 Web Worker）。
    if (!pdf) {
      try {
        window.Worker = function () { throw new Error('worker disabled'); };
        // fake worker 会在主线程 import() worker 源码，需要带 export 的原始 module 版本。
        pdfjsLib.GlobalWorkerOptions.workerSrc = moduleWorkerUrl;
        var task2 = openDocument();
        pdf = await withTimeout(task2.promise, 15000);
      } finally {
        window.Worker = RealWorker;
      }
    }
    if (!pdf) throw new Error('无法解析 PDF 文件');
    totalPages = pdf.numPages || 0;
    currentPage = Math.min(Math.max(1, INITIAL_PAGE), Math.max(1, totalPages));
    hideMsg();
    send({ type: 'ready', page: currentPage, totalPages: totalPages });
    await renderPage(currentPage);
    window.addEventListener('resize', function () { renderPage(currentPage); });
  } catch (e) {
    fail(e);
  }
})().catch(fail);
</script>
</body>
</html>
''';
