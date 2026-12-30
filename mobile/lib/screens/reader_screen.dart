import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/gestures.dart' show TapUpDetails;
import 'package:flutter/material.dart';
import 'package:flutter/rendering.dart' show SelectionArea, SelectedContent;
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/config_store.dart';
import '../reader/bookmarks.dart';
import '../reader/epub_pdf_view.dart';
import '../reader/page_turn.dart';
import '../reader/progress_sheet.dart';
import '../reader/reader_settings_sheet.dart';
import '../reader/reader_theme.dart';
import '../reader/replace_rules.dart';
import '../reader/toc_sheet.dart';
import '../reader/txt_chapters.dart';
import '../reader/txt_paginator.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../tts/tts_service.dart';
import 'replace_rules_screen.dart';

/// 阅读页：同时支持「本地书」与「书源在线章节」两种模式，界面照开源阅读（Legado）。
///
/// 本地书（`book` 传入书架条目 `BookshelfEntry` 的 JSON）：
/// - `txt`：[TxtPaginator] 按容器尺寸自绘分页，5 种翻页方式、目录（按「第…章」切章）、
///   书签、选文操作、自动阅读、音量键翻页；
/// - `epub` / `pdf`：交给 [EpubReaderView] / [PdfReaderView]（WebView + 本地 JS）。
///
/// 在线章节（传 `sourceId` + `bookUrl` + `chapter`）：
/// - `sources.book_info` / `sources.toc` / `sources.content`，章节预加载下一章。
///
/// 通用：顶栏（返回 / 书名 / 章节名 / 更多）、底部工具栏（目录 / 进度 / 听书 / 夜间 / 设置）、
/// 中间点击呼出菜单并进入沉浸式全屏、设置面板持久化到 `SharedPreferences`。
class ReaderScreen extends StatefulWidget {
  const ReaderScreen({
    super.key,
    required this.bridge,
    this.book,
    this.sourceId = '',
    this.bookUrl = '',
    this.chapter = 0,
    this.title = '',
    this.author = '',
    this.bookId,
    this.totalChapters = 0,
  });

  /// Rust 引擎桥（[NativeBridge]）。
  final NativeBridge bridge;

  /// 本地书条目（书架 `BookshelfEntry` 的 JSON）；在线模式可不传。
  final Map<String, dynamic>? book;

  /// 在线模式：书源 id。
  final String sourceId;

  /// 在线模式：书籍详情页地址（`book_url`）。
  final String bookUrl;

  /// 在线模式：初始章节序号（从 0 开始）；0 时若有书架进度则自动续读。
  final int chapter;

  final String title;
  final String author;

  /// 可选的书籍 id（在线模式已加入书架时传，用于保存进度）。
  final int? bookId;

  /// 可选的在线书总章数。
  final int totalChapters;

  @override
  State<ReaderScreen> createState() => _ReaderScreenState();
}

class _ReaderScreenState extends State<ReaderScreen>
    with WidgetsBindingObserver, TickerProviderStateMixin {
  // ---------------------------------------------------------------- 模式 / 基础

  bool _isOnline = false;
  String _format = '';
  String _filePath = '';
  Uint8List? _fileBytes;
  String _fullText = '';
  bool _loading = true;
  bool _booting = false;
  bool _disposed = false;
  String _error = '';
  bool _menuVisible = false;

  // ---------------------------------------------------------------- 书籍信息

  String _bookTitle = '';
  String _bookAuthor = '';
  String _bookCover = '';
  String _bookKind = '';
  int? _bookId;
  String _sourceId = '';
  String _bookUrl = '';
  int _requestedChapter = 0;
  int _totalChapters = 0;

  // ---------------------------------------------------------------- 设置

  // 先给一份默认配置：首帧可能早于读盘完成，避免访问时抛「未初始化」。
  ReaderConfig _config = ReaderConfig();
  final Map<String, dynamic> _pendingSettings = <String, dynamic>{};
  Timer? _settingsTimer;
  ReaderPalette _enginePalette = readerPaletteById('warm');
  double _ttsRate = 1.0;
  String _ttsVoice = '';
  String _ttsVoiceLocale = '';
  String _ttsEngine = '';
  bool _ttsAutoNext = true;
  // v3.12 AC5：「启用听书」开关（data_screen 写入的 tts_enabled）真正控制听书入口。
  // 默认开（老用户没设过这个键时听书照常显示）。
  bool _ttsEnabled = true;
  int _sleepMinutes = 0;
  Timer? _sleepTickTimer;

  // ---------------------------------------------------------------- 文字替换

  /// 文字替换规则（`SharedPreferences` 的 `reader_replace_rules`），打开阅读页时读一次。
  ReplaceRuleStore _replaceRules = const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);

  /// 本地 TXT 的原文：规则变更时用原文重算，不重读文件。
  String _rawFullText = '';

  /// 在线书规则变更后要恢复的章内字符偏移（分页模式下按百分比换算）。
  int? _pendingOnlineAnchor;

  // ---------------------------------------------------------------- 书签 / 目录

  late final BookmarkStore _bookmarks;
  List<Bookmark> _bookmarkList = <Bookmark>[];
  String _bookmarkKey = 'default';
  List<TxtChapter> _txtChapters = <TxtChapter>[];

  // ---------------------------------------------------------------- TXT 分页

  TxtPaginator? _paginator;
  String _paginatorKey = '';
  int _pageIndex = 0;
  int _initialTxtOffset = 0;
  int? _pendingAnchor;
  bool _paginationRefreshScheduled = false;
  int _txtOffset = 0;

  /// 每一页一个选区焦点节点：翻页时选区不串到新页。
  final Map<int, FocusNode> _pageFocusNodes = <int, FocusNode>{};

  /// 本次翻页方向：1 = 往后翻，-1 = 往前翻（决定动画从哪边进）。
  int _turnDirection = 1;

  /// 横向滑动累计位移（跟手翻页用）。
  double _dragDx = 0;

  /// 是否正在横向拖动（拖动时翻页画面完全跟手）。
  bool _turnDragging = false;

  /// 跟手翻页进度（0 = 停在当前页，1 = 已拖满一整页）。
  double _turnProgress = 0;

  /// 页眉 / 页脚的高度（分页时要扣掉，否则最后一行会被压住）。
  static const double _headerBarHeight = 22;

  /// 页脚（时间 + 页码）占的高度，分页时要扣掉，否则最后一行会被压住。
  static const double _footerHeight = 24;

  /// EPUB / PDF 高亮定位失败时只提示一次（避免每段都弹一条）。
  bool _ttsHighlightFallbackShown = false;

  FocusNode _focusFor(int page) =>
      _pageFocusNodes.putIfAbsent(page, () => FocusNode());

  // ---------------------------------------------------------------- EPUB / PDF

  GlobalKey<EpubReaderViewState> _epubKey = GlobalKey<EpubReaderViewState>();
  GlobalKey<PdfReaderViewState> _pdfKey = GlobalKey<PdfReaderViewState>();
  String _initialCfi = '';
  int _initialPage = 1;
  ReaderLocation? _epubLocation;
  ReaderLocation? _pdfLocation;

  // ---------------------------------------------------------------- 在线章节

  String _chapterTitle = '';
  String _chapterContent = '';
  String _chapterNextUrl = '';
  int _chapterIndex = 0;
  double _chapterPercent = 0;
  bool _chapterLoading = false;
  bool _adding = false;
  final Map<int, String> _chapterTitles = <int, String>{};

  /// 章节双缓冲：当前章 + 下一章的正文缓存（修掉「预取了就丢」）。
  final Map<int, _ChapterData> _chapterCache = <int, _ChapterData>{};

  /// 正在后台预取下一章（网络未回来时正文区显示占位页，而不是整屏遮罩）。
  bool _nextChapterPrefetching = false;
  final ScrollController _scrollController = ScrollController();
  bool _hasPendingScroll = false;
  double _pendingScrollPercent = 0;
  bool _tocLoading = false;
  bool _tocLoaded = false;
  String _lastFetchError = '';

  /// 在线书的章节分页器（「上下滚动」以外的翻页方式复用 TXT 的分页）。
  TxtPaginator? _onlinePaginator;

  /// 章节分页的签名（章号 + 正文长度 + 尺寸 + 字号），变了就重排。
  String _onlinePaginatorKey = '';

  /// 在线书当前页码。
  int _onlinePageIndex = 0;

  // ---------------------------------------------------------------- 自动阅读 / 其它

  Timer? _autoTimer;
  bool _autoPlaying = false;
  Timer? _clockTimer;
  Timer? _batteryTimer;
  DateTime? _clockNow;
  double? _battery;

  /// 电量刷新间隔（原生 MethodChannel 读一次，60 秒一次足够）。
  static const Duration batteryRefreshInterval = Duration(seconds: 60);

  /// 自动阅读等翻页动画播完才计时（`PageTurnPage.onPageTurned` 置位）。
  bool _pageTurnDone = true;
  final FocusNode _selectionFocusNode = FocusNode();
  String _selectedText = '';

  void _onTextChanged(SelectedContent? content) {
    _selectedText = (content?.plainText ?? '').trim();
  }
  final _KeyboardKeyboardListener _keyboardListener = _KeyboardKeyboardListener();

  // ---------------------------------------------------------------- 保存的进度

  int _savedChapter = 0;
  int _savedPage = 0;
  double _savedPercent = 0;
  String _savedLocator = '';
  Map<String, dynamic>? _pendingProgress;
  Timer? _progressTimer;

  // ---------------------------------------------------------------- 阅读时长

  int? _sessionId;
  DateTime? _sessionStartedAt;
  bool _sessionStarting = false;

  bool get _isLocalTxt => !_isOnline && _format == 'txt';

  bool get _isLocalEpub => !_isOnline && _format == 'epub';

  bool get _isLocalPdf => !_isOnline && _format == 'pdf';

  /// 书身份（bookKey）：在线书用 bookUrl（没有就用书名），本地书用文件路径（没有就用书名）。
  /// 规则的「仅本书生效」就是把这个 key 填进规则的 scope。
  String get _replaceBookKey {
    if (_isOnline) return _bookUrl.isNotEmpty ? _bookUrl : _bookTitle;
    return _filePath.isNotEmpty ? _filePath : _bookTitle;
  }

  bool get _scrollMode =>
      // 「上下滚动」翻页方式才走滚动布局；「点击区域=上下翻页」只是点按时的翻页方向，
      // 不能顺带把横向滑动翻页禁掉。
      _config.pageTurn.usesScroll;

  /// 手机当前是否为深色主题（「跟随系统」用）。
  bool get _systemDark =>
      WidgetsBinding.instance.platformDispatcher.platformBrightness == Brightness.dark;

  /// 实际生效的背景色：开了「跟随系统」时，深色手机用夜间黑、浅色手机用米黄。
  String get _effectivePaletteId {
    if (_config.followSystem) return _systemDark ? 'dark' : 'warm';
    return _config.paletteId;
  }

  ReaderPalette get _palette {
    final String paletteId = _effectivePaletteId;
    if (_config.useCustomBackground) {
      final Color? custom = parseHexColor(_config.customBg);
      if (custom != null) {
        final ReaderPalette base = readerPaletteById(paletteId);
        return base.copyWithBackground(custom);
      }
    }
    return readerPaletteById(paletteId);
  }

  /// 当前文字色（含自定义文字色）的 `#RRGGBB`，给 EPUB / PDF 网页用。
  String get _foregroundHex {
    final int value = _foreground.value & 0xFFFFFF;
    return '#${value.toRadixString(16).padLeft(6, '0')}';
  }

  Color get _foreground {
    if (_config.useCustomForeground) {
      return parseHexColor(_config.customFg) ?? _palette.foreground;
    }
    return _palette.foreground;
  }

  String get _headerTitle {
    if (_isOnline) {
      if (_bookTitle.isNotEmpty) return _bookTitle;
      if (_chapterTitle.isNotEmpty) return _chapterTitle;
      return '在线章节';
    }
    return _bookTitle.isNotEmpty ? _bookTitle : '阅读';
  }

  String get _currentChapterLabel {
    if (_isOnline) return _chapterTitle.isEmpty ? '当前章' : _chapterTitle;
    if (_isLocalTxt && _txtChapters.isNotEmpty) {
      final int idx = chapterIndexOf(_txtChapters, _paginator?.pageAt(_pageIndex).start ?? 0);
      return _txtChapters[idx].title;
    }
    return _bookTitle;
  }

  bool get _showsHeader => _config.header.visible;

  bool get _showsFooter => _config.footer.visible;

  /// 页眉 / 页脚占据的高度（分页与排版视口都要让开，不能撑满整页）。
  double _chromeHeight() => (_showsHeader ? _headerBarHeight : 0) +
      (_showsFooter ? _footerHeight : 0);

  /// 页眉 / 页脚某一栏的文本。
  String _headerText(ReaderHeaderField field) {
    final _PageInfo info = _progressPageInfo();
    return headerFieldText(
      field,
      chapter: _currentChapterLabel,
      title: _bookTitle,
      now: _clockNow ?? DateTime.now(),
      battery: _battery,
      page: info.page,
      totalPages: info.total,
      percent: info.percent,
    );
  }

  /// 页眉 / 页脚一条（左 / 中 / 右三栏），高度参与排版视口扣减。
  /// 页眉 / 页脚一条（左 / 中 / 右三栏），高度参与排版视口扣减。
  Widget _chromeBar(ReaderHeaderConfig config, double height) {
    if (!config.visible) return const SizedBox.shrink();
    final TextStyle style = TextStyle(fontSize: 11, height: 1.2, color: _palette.muted);
    return Container(
      height: height,
      color: _palette.background,
      padding: EdgeInsets.symmetric(horizontal: _config.marginLeft),
      alignment: Alignment.center,
      child: Row(
        children: <Widget>[
          Expanded(
            child: Text(_headerText(config.left), textAlign: TextAlign.left,
                style: style, maxLines: 1, overflow: TextOverflow.ellipsis),
          ),
          Expanded(
            child: Text(_headerText(config.middle), textAlign: TextAlign.center,
                style: style, maxLines: 1, overflow: TextOverflow.ellipsis),
          ),
          Expanded(
            child: Text(_headerText(config.right), textAlign: TextAlign.right,
                style: style, maxLines: 1, overflow: TextOverflow.ellipsis),
          ),
        ],
      ),
    );
  }

  bool get _canGoNext {
    if (!_isOnline) return false;
    if (_totalChapters > 0) return _chapterIndex + 1 < _totalChapters;
    return _chapterNextUrl.isNotEmpty;
  }

  bool get _canGoPrev => _isOnline && _chapterIndex > 0;

  String get _epubInitialCfi {
    final String current = _epubLocation?.locator ?? '';
    return current.isNotEmpty ? current : _initialCfi;
  }

  int get _pdfInitialPage {
    final int current = _pdfLocation?.page ?? 0;
    return current > 0 ? current : _initialPage;
  }

  // ---------------------------------------------------------------- 生命周期

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _scrollController.addListener(_onScroll);
    _keyboardListener.add(_onKeyEvent);
    _webTurnController = AnimationController(
      vsync: this,
      duration: _webTransitionDuration,
    )..addListener(_onWebTurnTick);
    _clockNow = DateTime.now();
    // 听书状态（当前段 / 进度 / 定时剩余）变化时重绘正文（高亮跟着走）。
    // 直接监听 TtsService 的 notifyListeners，不再靠定时 setState。
    TtsService.instance.addListener(_onTtsChanged);
    // 时间每秒刷新一次，但只在页眉 / 页脚真的显示时间时才重绘，
    // 否则每秒钟白重建一次整页（在线书 + WebView 时很费）。
    _clockTimer = Timer.periodic(const Duration(seconds: 1), (_) {
      if (!mounted || _disposed) return;
      final DateTime now = DateTime.now();
      if (now.minute == _clockNow?.minute && now.second == _clockNow?.second) return;
      // 只在页眉 / 页脚真的显示时间时才重绘，否则每秒钟白重建一次整页
      //（在线书 + WebView 时很费）。
      if (!_config.headerUsesTime && !_config.footerUsesTime) return;
      _clockNow = now;
      setState(() {});
    });
    _initFromWidget();
    unawaited(_boot());
  }

  /// 听书状态变化：正文高亮 / 播放面板跟着刷新（高亮是 `notifyListeners` 驱动的）。
  void _onTtsChanged() {
    if (!mounted || _disposed) return;
    setState(() {});
  }

  @override
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    TtsService.instance.removeListener(_onTtsChanged);
    _keyboardListener.dispose();
    _scrollController.removeListener(_onScroll);
    _scrollController.dispose();
    _autoTimer?.cancel();
    _clockTimer?.cancel();
    _batteryTimer?.cancel();
    _sleepTickTimer?.cancel();
    _sleepTickTimer = null;
    _progressTimer?.cancel();
    _settingsTimer?.cancel();
    _webTurnController?.dispose();
    _webTurnController = null;
    TtsService.instance.setChapterHandlers(onNext: null, onPrev: null);
    _flushBeforeClose();
    unawaited(_endSession());
    unawaited(_flushSettings());
    unawaited(TtsService.instance.stop());
    _restoreSystemUi();
    for (final FocusNode node in _pageFocusNodes.values) {
      node.dispose();
    }
    _pageFocusNodes.clear();
    super.dispose();
  }

  @override
  /// 手机切换深浅色主题：开了「跟随系统」时阅读页立刻换配色。
  @override
  void didChangePlatformBrightness() {
    if (_disposed || !_config.followSystem) return;
    if (!mounted) return;
    setState(() {});
    _applySystemUi();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.paused ||
        state == AppLifecycleState.inactive ||
        state == AppLifecycleState.detached) {
      _progressTimer?.cancel();
      _progressTimer = null;
      if (_pendingProgress == null) {
        _pendingProgress = _currentProgressParams();
      }
      unawaited(_flushProgress());
      unawaited(_flushSettings());
      _restoreSystemUi();
    }
  }

  @override
  void didChangeMetrics() {
    super.didChangeMetrics();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted && !_disposed) setState(() {});
    });
  }

  void _initFromWidget() {
    final Map<String, dynamic> book = _asMap(widget.book);
    final String argSid = widget.sourceId.trim();
    final String argUrl = widget.bookUrl.trim();
    final String bookSid = _text(book['source_id']);
    final String bookUrl = _text(book['source_url']);
    final String bookPath = _text(book['file_path']);
    final String bookFmt = _text(book['format']).toLowerCase();

    _bookTitle = widget.title.isNotEmpty ? widget.title : _text(book['title']);
    _bookAuthor = widget.author.isNotEmpty ? widget.author : _text(book['author']);
    _bookCover = _text(book['cover']);
    _bookKind = _text(book['category']);
    final int bookKeyId = _int(book['id']);
    _bookId = widget.bookId ?? (bookKeyId > 0 ? bookKeyId : null);
    _requestedChapter = widget.chapter > 0 ? widget.chapter : _int(book['current_chapter']);
    _totalChapters = widget.totalChapters > 0 ? widget.totalChapters : _int(book['total_chapters']);

    final bool onlineByArgs = argSid.isNotEmpty && argUrl.isNotEmpty;
    final bool onlineByBook =
        bookFmt == 'online' || (bookPath.isEmpty && bookSid.isNotEmpty && bookUrl.isNotEmpty);
    _isOnline = onlineByArgs || onlineByBook;

    if (_isOnline) {
      _sourceId = onlineByArgs ? argSid : bookSid;
      _bookUrl = onlineByArgs ? argUrl : bookUrl;
    } else {
      _filePath = bookPath;
      _format = bookFmt.isNotEmpty ? bookFmt : _guessFormat(bookPath);
    }
    _bookmarkKey = BookmarkStore.bookKey(
      '${_bookId ?? 0}',
      _sourceId,
      _filePath.isNotEmpty ? _filePath : _bookUrl,
    );
  }

  // ---------------------------------------------------------------- 启动

  Future<void> _boot() async {
    if (_booting || _disposed) return;
    _booting = true;
    _loading = true;
    _error = '';
    try {
      await _loadSettings();
      if (!mounted || _disposed) return;
      await _loadReplaceRules();
      if (!mounted || _disposed) return;
      _bookmarks = BookmarkStore(await SharedPreferences.getInstance());
      await _loadBookmarks();
      if (_isOnline) {
        await _bootOnline();
      } else {
        await _bootLocal();
      }
      // 通知栏「上一章 / 下一章」交给本阅读器；关闭阅读器时在 dispose 里清空。
      TtsService.instance.setChapterHandlers(
        onNext: () => _ttsGoChapter(1),
        onPrev: () => _ttsGoChapter(-1),
      );
      _refreshBattery();
    } catch (error) {
      if (mounted && !_disposed) {
        setState(() {
          _loading = false;
          _error = '打开失败：$error';
        });
      }
    } finally {
      _booting = false;
    }
  }

  /// 读文字替换规则；读盘失败按「总开关开着 + 空规则」处理（不做任何替换）。
  Future<void> _loadReplaceRules() async {
    try {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      _replaceRules = ReplaceRuleStore.load(prefs);
    } catch (_) {
      _replaceRules = const ReplaceRuleStore(enabled: true, rules: <ReplaceRule>[]);
    }
  }

  /// v3.14：给自带阅读器（EPUB / PDF 的 WebView）用的规则 JSON。
  ///
  /// 先用和开源阅读同一套 `rulesForBook` 按书名/路径归一化过滤，再把 scope/excludeScope
  /// 清空（已按书筛过），这样自带阅读器和开源阅读对「仅本书」的判定完全一致。
  String _builtinReplaceRulesJson() {
    final List<ReplaceRule> picked = _replaceRules
        .rulesForBook(bookKey: _replaceBookKey, title: _bookTitle)
        .map((ReplaceRule r) => r.copyWith(scope: '', excludeScope: ''))
        .toList();
    return ReplaceRuleStore(enabled: _replaceRules.enabled, rules: picked)
        .encodeJson();
  }

  /// 对一段正文 / 标题执行当前替换规则（总开关关着或没有规则时原样返回）。
  Future<String> _applyRules(String text, {bool isTitle = false}) async {
    final ReplaceRuleStore store = _replaceRules;
    if (text.isEmpty || !store.hasActiveRules) return text;
    try {
      final ReplaceResult result = await applyReplaceRules(
        text,
        store.rules,
        bookKey: _replaceBookKey,
        title: _bookTitle,
        isTitle: isTitle,
      );
      return result.text;
    } catch (_) {
      return text;
    }
  }

  /// TXT 分章并把目录标题也按「作用于目录标题」的规则替换。
  Future<List<TxtChapter>> _splitTxtChaptersWithRules(String text) async {
    final List<TxtChapter> raw = splitTxtChapters(text, bookTitle: _bookTitle);
    final List<TxtChapter> out = <TxtChapter>[];
    for (final TxtChapter chapter in raw) {
      final String title = await _applyRules(chapter.title, isTitle: true);
      out.add(TxtChapter(
        index: chapter.index,
        title: title,
        start: chapter.start,
        end: chapter.end,
        volume: chapter.volume,
      ));
    }
    return out;
  }

  Future<void> _loadSettings() async {
    // 1) 引擎侧设置（主题 / 字号 / 行距 / TTS），沿用旧键位。
    Map<String, dynamic> settings = <String, dynamic>{};
    try {
      final Map<String, dynamic> res = await widget.bridge.call('settings.get');
      if (res['ok'] == true) settings = _asMap(res['settings']);
    } catch (_) {}

    // 2) 本地偏好（`reader_*`），优先级更高；缺项回落到引擎值。
    SharedPreferences prefs;
    try {
      prefs = await SharedPreferences.getInstance();
    } catch (_) {
      prefs = await SharedPreferences.getInstance();
    }
    _config = ReaderConfig.fromPrefs(prefs);
    if (settings.isNotEmpty) {
      final ReaderConfig fromEngine = ReaderConfig.fromSettings(settings);
      // 引擎键只在本地未设置过时生效：字号 / 行距 / 主题。
      // 字号在本机是小数存的（persist 写的是 double），这里不能按字符串读，否则一读就抛类型错误。
      if (prefs.getDouble(kFontSize) == null) _config.fontSize = fromEngine.fontSize;
      if (prefs.getDouble(kLineHeight) == null) _config.lineHeight = fromEngine.lineHeight;
      if (prefs.getString(kPaletteId) == null) _config.paletteId = fromEngine.paletteId;
    }
    _enginePalette = readerPaletteById(_config.paletteId);
    // 倍速口径：直接存 0.5–2.0 的浮点。老库里存的是旧的「×180」口径（>2.0），
    // 读到时按 180 字/分反算回来，避免老用户一下变成 2 倍速。
    _ttsRate = _readTtsRate(_double(settings['tts_rate'], 180));
    _ttsVoice = _text(settings['tts_voice']);
    _ttsVoiceLocale = _text(settings['tts_voice_locale']);
    _ttsEngine = _text(settings['tts_engine']);
    _ttsAutoNext = settings['tts_auto_next'] != false;
    // v3.12 AC5：读「启用听书」开关（data_screen 写入的同一个键），关掉时不显示听书入口。
    _ttsEnabled = settings['tts_enabled'] != false;

    try {
      final TtsService tts = TtsService.instance;
      await tts.setRate(_ttsRate);
      tts.setAutoNext(_ttsAutoNext);
      if (_ttsVoice.isNotEmpty) {
        await tts.setVoice(_ttsVoice, locale: _ttsVoiceLocale);
      }
      if (_ttsEngine.isNotEmpty) {
        await tts.setEngine(_ttsEngine);
      }
    } catch (_) {}
    _startSleepTick();
    _applyOrientation();
    _applySystemUi();
  }

  /// 定时关闭的剩余时间每秒刷新一次（只驱动界面重绘，计时本身在 TtsService 里）。
  void _startSleepTick() {
    _sleepTickTimer?.cancel();
    _sleepTickTimer = Timer.periodic(const Duration(seconds: 1), (_) {
      if (!mounted || _disposed) {
        _sleepTickTimer?.cancel();
        _sleepTickTimer = null;
        return;
      }
      if (TtsService.instance.sleepTimerRunning) setState(() {});
    });
  }

  Future<void> _loadBookmarks() async {
    try {
      _bookmarkList = await _bookmarks.load(_bookmarkKey);
    } catch (_) {
      _bookmarkList = <Bookmark>[];
    }
  }

  // ---------------------------------------------------------------- 本地书

  Future<void> _bootLocal() async {
    _fullText = '';
    _rawFullText = '';
    _fileBytes = null;
    _paginator = null;
    _paginatorKey = '';
    _onlinePaginator = null;
    _onlinePaginatorKey = '';
    _onlinePageIndex = 0;
    _pageIndex = 0;
    _pendingAnchor = null;
    _epubLocation = null;
    _pdfLocation = null;
    _pdfReflow = false;
    _error = '';

    if (_filePath.isEmpty) {
      setState(() {
        _loading = false;
        _error = '这本书没有本地文件路径，无法打开。';
      });
      return;
    }
    if (!const <String>{'txt', 'epub', 'pdf', 'mobi', 'azw3', 'azw', 'prc'}.contains(_format)) {
      final String label = _format.isEmpty ? '未知' : '.$_format';
      setState(() {
        _loading = false;
        _error = '暂不支持 $label 格式（当前支持 TXT / EPUB / PDF / MOBI / AZW3）。';
      });
      return;
    }

    await _loadSavedProgress(_bookId);
    if (!mounted || _disposed) return;

    final Map<String, dynamic> res =
        await widget.bridge.call('reader.read_file', <String, dynamic>{'path': _filePath});
    if (!mounted || _disposed) return;
    if (res['ok'] != true) {
      setState(() {
        _loading = false;
        _error = '读取文件失败：${res['error'] ?? '未知错误'}';
      });
      return;
    }

    if (_bookTitle.isEmpty) {
      final String fileTitle = _text(res['title']);
      if (fileTitle.isNotEmpty) _bookTitle = fileTitle;
    }
    final String resFormat = _text(res['format']).toLowerCase();
    if (resFormat == 'txt' || resFormat == 'epub' || resFormat == 'pdf') {
      _format = resFormat;
    }

    if (_format == 'txt') {
      String text = res['text'] is String ? res['text'] as String : '';
      if (text.isEmpty && res['base64'] is String) {
        try {
          text = utf8.decode(base64Decode(res['base64'] as String));
        } catch (_) {
          text = '';
        }
      }
      // 先按规则替换再分章分页；原文留在 _rawFullText，规则变更时用原文重算。
      _rawFullText = text;
      text = await _applyRules(text);
      if (!mounted || _disposed) return;
      _fullText = text;
      _txtChapters = await _splitTxtChaptersWithRules(text);
      if (!mounted || _disposed) return;
      _initialTxtOffset = _resolveTxtInitialOffset(text);
      _paginator = null;
      _paginatorKey = '';
      _pageIndex = 0;
      _pendingAnchor = _initialTxtOffset > 0 ? _initialTxtOffset : null;
      _txtOffset = _initialTxtOffset;
      setState(() => _loading = false);
    } else {
      final String b64 = res['base64'] is String ? res['base64'] as String : '';
      if (b64.isEmpty) {
        setState(() {
          _loading = false;
          _error = '文件内容为空，或该格式暂不支持（缺少 base64 数据）。';
        });
        return;
      }
      Uint8List bytes;
      try {
        bytes = base64Decode(b64);
      } catch (error) {
        setState(() {
          _loading = false;
          _error = '文件解码失败：$error';
        });
        return;
      }
      _fileBytes = bytes;
      if (_format == 'epub') {
        _epubLocation = null;
        _initialCfi = _looksLikeCfi(_savedLocator) ? _savedLocator : '';
        _epubKey = GlobalKey<EpubReaderViewState>();
      } else if (_format == 'pdf') {
        _pdfLocation = null;
        final int fromLocator = int.tryParse(_savedLocator.trim()) ?? 0;
        final int page = _savedPage > 0 ? _savedPage : fromLocator;
        _initialPage = page > 0 ? page : 1;
        _pdfKey = GlobalKey<PdfReaderViewState>();
      }
      setState(() => _loading = false);
    }

    unawaited(_startSession());
  }

  int _resolveTxtInitialOffset(String text) {
    final int max = text.length;
    if (max <= 0) return 0;
    final int fromLocator = int.tryParse(_savedLocator.trim()) ?? -1;
    if (fromLocator >= 0) {
      return fromLocator > max ? max : fromLocator;
    }
    if (_savedPercent > 0) {
      return (_savedPercent * max).round().clamp(0, max).toInt();
    }
    return 0;
  }

  // ---------------------------------------------------------------- 在线章节

  Future<void> _bootOnline() async {
    if (_sourceId.isEmpty || _bookUrl.isEmpty) {
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '缺少书源或书籍地址，无法打开在线章节。';
        });
      }
      return;
    }
    _chapterContent = '';
    _chapterTitle = '';
    _chapterNextUrl = '';
    _chapterPercent = 0;
    _chapterTitles.clear();
    _tocLoaded = false;

    await _resolveOnlineMeta();
    if (!mounted || _disposed) return;

    int target = _requestedChapter;
    if (target <= 0 && (widget.book != null || widget.bookId != null) && _savedChapter > 0) {
      target = _savedChapter;
    }
    if (target < 0) target = 0;
    if (_totalChapters > 0 && target >= _totalChapters) target = _totalChapters - 1;
    final double initialPercent =
        (target == _savedChapter && _savedPercent > 0) ? _savedChapterPercent(target) : 0.0;

    final _ChapterData? data = await _fetchChapter(target);
    if (!mounted || _disposed) return;
    if (data == null) {
      setState(() {
        _loading = false;
        _error = '加载章节失败：${_lastFetchError.isEmpty ? '未知错误' : _lastFetchError}';
      });
      return;
    }

    _applyChapter(data, scrollPercent: initialPercent);
    setState(() => _loading = false);
    unawaited(_loadToc());
    unawaited(_startSession());
    unawaited(_preloadNextChapter());
    _scheduleProgress(_onlineProgressParams(), immediate: true);
  }

  Future<void> _resolveOnlineMeta() async {
    if (_bookTitle.isEmpty) {
      try {
        final Map<String, dynamic> res = await widget.bridge.call(
          'sources.book_info',
          <String, dynamic>{'source_id': _sourceId, 'book_url': _bookUrl},
        );
        if (res['ok'] == true) {
          final Map<String, dynamic> b = _asMap(res['book']);
          if (_bookTitle.isEmpty) _bookTitle = _text(b['title']);
          if (_bookAuthor.isEmpty) _bookAuthor = _text(b['author']);
          if (_bookCover.isEmpty) _bookCover = _text(b['cover']);
          if (_bookKind.isEmpty) {
            final String kind = _text(b['category']);
            _bookKind = kind.isNotEmpty ? kind : _text(b['kind']);
          }
          final int tc = _int(b['total_chapters']);
          if (tc > 0 && _totalChapters <= 0) _totalChapters = tc;
        }
      } catch (_) {}
    }
    if (_bookId == null) {
      await _findShelfEntry();
    }
    if (_bookId != null && _bookId! > 0) {
      await _loadSavedProgress(_bookId);
    }
  }

  Future<void> _findShelfEntry() async {
    try {
      bool matched = await _scanShelfForEntry(_bookTitle);
      if (!matched && _bookTitle.isNotEmpty) {
        matched = await _scanShelfForEntry('');
      }
    } catch (_) {}
  }

  Future<bool> _scanShelfForEntry(String query) async {
    final Map<String, dynamic> params = <String, dynamic>{};
    if (query.isNotEmpty) params['q'] = query;
    final Map<String, dynamic> res = await widget.bridge.call('bookshelf.list', params);
    if (res['ok'] != true || res['items'] is! List) return false;
    for (final Object? raw in res['items'] as List<dynamic>) {
      if (raw is! Map) continue;
      final Map<String, dynamic> item = _asMap(raw);
      final String sid = _text(item['source_id']);
      final String surl = _text(item['source_url']);
      final bool sameSource = sid.isNotEmpty && sid == _sourceId && surl == _bookUrl;
      final bool sameUrlAndTitle = surl.isNotEmpty &&
          surl == _bookUrl &&
          _bookTitle.isNotEmpty &&
          _text(item['title']) == _bookTitle;
      if (!sameSource && !sameUrlAndTitle) continue;
      final int id = _int(item['id']);
      if (id > 0) _bookId = id;
      if (_bookTitle.isEmpty) _bookTitle = _text(item['title']);
      if (_bookAuthor.isEmpty) _bookAuthor = _text(item['author']);
      if (_bookCover.isEmpty) _bookCover = _text(item['cover']);
      final int tc = _int(item['total_chapters']);
      if (tc > 0 && _totalChapters <= 0) _totalChapters = tc;
      return true;
    }
    return false;
  }

  Future<void> _loadToc() async {
    if (_tocLoading || _tocLoaded) return;
    _tocLoading = true;
    try {
      final Map<String, dynamic> res = await widget.bridge.call(
        'sources.toc',
        <String, dynamic>{'source_id': _sourceId, 'book_url': _bookUrl},
      );
      if (res['ok'] == true && res['chapters'] is List) {
        final Map<int, String> titles = <int, String>{};
        int maxIndex = -1;
        int count = 0;
        for (final Object? raw in res['chapters'] as List<dynamic>) {
          if (raw is! Map) continue;
          final Map<String, dynamic> c = _asMap(raw);
          final int idx = _int(c['index']);
          final int useIdx = idx >= 0 ? idx : count;
          final String title = _text(c['title']);
          if (title.isNotEmpty) titles[useIdx] = title;
          if (useIdx > maxIndex) maxIndex = useIdx;
          count++;
        }
        // 目录标题同样按「作用于目录标题」的规则替换。
        for (final MapEntry<int, String> entry in titles.entries.toList()) {
          titles[entry.key] = await _applyRules(entry.value, isTitle: true);
        }
        if (!_disposed && mounted) {
          setState(() {
            _chapterTitles
              ..clear()
              ..addAll(titles);
            if (maxIndex >= 0) {
              _totalChapters = maxIndex + 1;
            } else if (count > 0) {
              _totalChapters = count;
            }
            if (_chapterTitle.isNotEmpty) _chapterTitles[_chapterIndex] = _chapterTitle;
          });
        }
        _tocLoaded = true;
      }
    } catch (_) {} finally {
      _tocLoading = false;
    }
  }

  Future<_ChapterData?> _fetchChapter(int index, {String chapterUrl = ''}) async {
    _lastFetchError = '';
    try {
      Map<String, dynamic> res = await _callContent(index, chapterUrl);
      if (res['ok'] != true && chapterUrl.isNotEmpty) {
        res = await _callContent(index, '');
      }
      if (res['ok'] != true) {
        _lastFetchError = _text(res['error'], fallback: '加载失败');
        return null;
      }
      final Object? rawIdx = res['chapter_index'];
      final int returnedIndex = rawIdx is num
          ? rawIdx.toInt()
          : (rawIdx is String ? (int.tryParse(rawIdx) ?? index) : index);
      final String rawTitle = _text(res['title']);
      // 章节标题按「作用于目录标题」的规则替换（回落的目录标题已经替换过，不再重复套）。
      final String title = rawTitle.isNotEmpty
          ? await _applyRules(rawTitle, isTitle: true)
          : (_chapterTitles[index] ?? '第 ${index + 1} 章');
      final String rawContent = res['content'] is String
          ? res['content'] as String
          : (res['content'] == null ? '' : '${res['content']}');
      // 正文按「作用于正文」的规则替换，在进 _chapterCache 之前完成。
      final String content = await _applyRules(rawContent);
      return _ChapterData(
        index: returnedIndex >= 0 ? returnedIndex : index,
        title: title,
        content: content,
        nextUrl: _text(res['next_url']),
      );
    } catch (error) {
      _lastFetchError = '$error';
      return null;
    }
  }

  Future<Map<String, dynamic>> _callContent(int index, String chapterUrl) {
    final Map<String, dynamic> params = <String, dynamic>{
      'source_id': _sourceId,
      'book_url': _bookUrl,
      'chapter_index': index,
    };
    if (chapterUrl.isNotEmpty) params['chapter_url'] = chapterUrl;
    return widget.bridge.call('sources.content', params);
  }

  /// 章节双缓冲预取：把下一章正文留在 [_chapterCache] 里，翻章时直接取（不再「取了就丢」）。
  Future<void> _preloadNextChapter() async {
    if (!_isOnline || _disposed || _chapterLoading) return;
    if (!_canGoNext) return;
    final int target = _chapterIndex + 1;
    if (_chapterCache.containsKey(target)) return;
    setState(() => _nextChapterPrefetching = true);
    try {
      final _ChapterData? data = await _fetchChapter(target, chapterUrl: _chapterNextUrl);
      if (_disposed) return;
      if (data != null) _chapterCache[target] = data;
    } finally {
      if (mounted) setState(() => _nextChapterPrefetching = false);
    }
  }

  void _applyChapter(_ChapterData data, {double? scrollPercent}) {
    _chapterIndex = data.index;
    _chapterTitle = data.title;
    _chapterContent = data.content;
    _chapterNextUrl = data.nextUrl;
    if (_chapterTitle.isNotEmpty) {
      _chapterTitles[_chapterIndex] = _chapterTitle;
    }
    final double pct = _clampDouble(scrollPercent ?? 0.0, 0.0, 1.0);
    _chapterPercent = pct;
    _pendingScrollPercent = pct;
    _hasPendingScroll = true;
    // 换了章：分页模式回到该章第一页；上一次规则变更留下的定位偏移作废。
    _onlinePageIndex = 0;
    _pendingOnlineAnchor = null;
    if (mounted) setState(() {});
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _disposed) return;
      if (!_scrollController.hasClients) return;
      final double max = _scrollController.position.maxScrollExtent;
      final double target = _hasPendingScroll ? (_pendingScrollPercent * max) : 0.0;
      _hasPendingScroll = false;
      _scrollController.jumpTo(target <= 0 ? 0.0 : target.clamp(0.0, max).toDouble());
    });
  }

  double _savedChapterPercent(int chapterIndex) {
    final String locator = _savedLocator;
    if (locator.startsWith('chapter:')) {
      final List<String> parts = locator.split(':');
      if (parts.length >= 3 && int.tryParse(parts[1]) == chapterIndex) {
        final int milli = int.tryParse(parts[2]) ?? 0;
        return _clampDouble(milli / 1000.0, 0, 1);
      }
    }
    if (chapterIndex == _savedChapter && _savedPercent > 0 && _totalChapters <= 0) {
      return _normalizePercent(_savedPercent);
    }
    return 0.0;
  }

  Future<void> _goChapter(int delta) async {
    if (!_isOnline || _chapterLoading) return;
    final int target = _chapterIndex + delta;
    if (target < 0) return;
    if (_totalChapters > 0 && target >= _totalChapters) return;
    if (delta > 0 && !_canGoNext) return;

    final TtsService tts = TtsService.instance;
    if (tts.state != TtsState.idle) {
      await tts.stop();
      if (!mounted || _disposed) return;
    }
    _progressTimer?.cancel();
    _progressTimer = null;
    _pendingProgress = _onlineProgressParams();
    unawaited(_flushProgress());

    // 双缓冲命中就直接切，不用等网络；没命中才进「下一章加载中」占位页。
    final _ChapterData? cached = _chapterCache[target];
    final bool fromCache = cached != null;
    setState(() => _chapterLoading = !fromCache);

    _ChapterData? data = cached;
    if (data == null) {
      data = await _fetchChapter(target, chapterUrl: delta > 0 ? _chapterNextUrl : '');
      if (!mounted || _disposed) return;
    }
    setState(() => _chapterLoading = false);
    if (data == null) {
      _showSnack('加载章节失败：${_lastFetchError.isEmpty ? '未知错误' : _lastFetchError}');
      return;
    }
    _chapterCache[target] = data;
    _applyChapter(data, scrollPercent: 0);
    _scheduleProgress(_onlineProgressParams(), immediate: true);
    unawaited(_preloadNextChapter());
  }

  Future<void> _addToShelf() async {
    if (_adding || !_isOnline || _disposed) return;
    setState(() => _adding = true);
    final String title =
        _bookTitle.isNotEmpty ? _bookTitle : (_chapterTitle.isNotEmpty ? _chapterTitle : '未命名');
    final Map<String, dynamic> params = <String, dynamic>{
      'title': title,
      'author': _bookAuthor,
      'cover': _bookCover,
      'category': _bookKind,
      'format': 'online',
      'source_id': _sourceId,
      'source_url': _bookUrl,
      'total_chapters': _totalChapters,
      'current_chapter': _chapterIndex,
      'status': 'reading',
    };
    final Map<String, dynamic> res = await widget.bridge.call('bookshelf.add', params);
    if (!mounted) return;
    setState(() => _adding = false);
    if (res['ok'] != true) {
      _showSnack('加入书架失败：${res['error'] ?? '未知错误'}');
      return;
    }
    final Map<String, dynamic> item = _asMap(res['item']);
    final int id = _int(item['id']);
    if (id > 0) {
      setState(() {
        _bookId = id;
        if (_bookTitle.isEmpty) _bookTitle = _text(item['title'], fallback: title);
        _bookmarkKey = BookmarkStore.bookKey('$id', _sourceId, _bookUrl);
      });
    }
    unawaited(_startSession());
    _scheduleProgress(_onlineProgressParams(), immediate: true);
    _showSnack('已加入书架');
  }

  void _onScroll() {
    if (_disposed || _loading) return;
    if (!_scrollController.hasClients) return;
    if (_isOnline) {
      final double max = _scrollController.position.maxScrollExtent;
      final double px = _scrollController.offset;
      final double next = max <= 0 ? 1.0 : (px / max).clamp(0.0, 1.0).toDouble();
      if ((next - _chapterPercent).abs() < 0.004) return;
      _chapterPercent = next;
      _scheduleProgress(_onlineProgressParams());
    }
  }

  // ---------------------------------------------------------------- 进度 / 会话

  Future<void> _loadSavedProgress(int? bookId) async {
    _savedChapter = 0;
    _savedPage = 0;
    _savedPercent = 0;
    _savedLocator = '';
    if (bookId == null || bookId <= 0) return;
    try {
      final Map<String, dynamic> res =
          await widget.bridge.call('bookshelf.get', <String, dynamic>{'id': bookId});
      if (res['ok'] != true) return;
      final Map<String, dynamic> p = _asMap(res['progress']);
      _savedChapter = _int(p['chapter_index']);
      _savedPage = _int(p['page_index']);
      _savedPercent = _normalizePercent(_double(p['percent'], 0));
      _savedLocator = _text(p['locator']);
      final Map<String, dynamic> item = _asMap(res['item']);
      if (_bookTitle.isEmpty) _bookTitle = _text(item['title']);
      if (_bookAuthor.isEmpty) _bookAuthor = _text(item['author']);
      final int tc = _int(item['total_chapters']);
      if (tc > 0 && _totalChapters <= 0) _totalChapters = tc;
    } catch (_) {}
  }

  Map<String, dynamic>? _currentProgressParams() {
    final int? id = _bookId;
    if (id == null || id <= 0) return null;
    if (_isOnline) return _onlineProgressParams();
    if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      if (p == null || p.pageCount == 0) return null;
      final TxtPage page = p.pageAt(_pageIndex);
      final double percent = ((_pageIndex + 1) / p.pageCount).clamp(0.0, 1.0).toDouble();
      return <String, dynamic>{
        'book_id': id,
        'chapter_index': 0,
        'chapter_title': _bookTitle,
        'page_index': _pageIndex,
        'total_pages': p.pageCount,
        'percent': percent,
        'locator': '${page.start}',
      };
    }
    if (_isLocalEpub) {
      final ReaderLocation? loc = _epubLocation;
      if (loc == null) return null;
      return <String, dynamic>{
        'book_id': id,
        'chapter_index': 0,
        'chapter_title': _bookTitle,
        'page_index': loc.page,
        'total_pages': loc.totalPages,
        'percent': _normalizePercent(loc.percent),
        'locator': loc.locator,
      };
    }
    if (_isLocalPdf) {
      final ReaderLocation? loc = _pdfLocation;
      if (loc == null) return null;
      return <String, dynamic>{
        'book_id': id,
        'chapter_index': 0,
        'chapter_title': _bookTitle,
        'page_index': loc.page,
        'total_pages': loc.totalPages,
        'percent': _normalizePercent(loc.percent),
        'locator': loc.locator.isEmpty ? '${loc.page}' : loc.locator,
      };
    }
    return null;
  }

  Map<String, dynamic> _onlineProgressParams() {
    double percent = _chapterPercent;
    if (_totalChapters > 0) {
      percent = (_chapterIndex + _chapterPercent) / _totalChapters;
    }
    return <String, dynamic>{
      'book_id': _bookId ?? 0,
      'chapter_index': _chapterIndex,
      'chapter_title': _chapterTitle,
      'page_index': 0,
      'total_pages': _totalChapters,
      'percent': _normalizePercent(percent),
      'locator': 'chapter:$_chapterIndex:${(_chapterPercent * 1000).round()}',
    };
  }

  void _scheduleProgress(Map<String, dynamic>? params, {bool immediate = false}) {
    if (params == null || _disposed) return;
    final int id = _int(params['book_id']);
    if (id <= 0) return;
    _pendingProgress = params;
    _progressTimer?.cancel();
    _progressTimer = null;
    if (immediate) {
      unawaited(_flushProgress());
    } else {
      _progressTimer = Timer(const Duration(milliseconds: 700), () {
        _progressTimer = null;
        unawaited(_flushProgress());
      });
    }
  }

  Future<void> _flushProgress() async {
    final Map<String, dynamic>? data = _pendingProgress;
    _pendingProgress = null;
    if (data == null) return;
    final int id = _int(data['book_id']);
    if (id <= 0) return;
    try {
      await widget.bridge.call('bookshelf.progress', data);
    } catch (_) {}
  }

  void _flushBeforeClose() {
    _progressTimer?.cancel();
    _progressTimer = null;
    if (_pendingProgress == null) {
      _pendingProgress = _currentProgressParams();
    }
    unawaited(_flushProgress());
  }

  Future<void> _startSession() async {
    final int? id = _bookId;
    if (id == null || id <= 0 || _sessionId != null || _sessionStarting || _disposed) return;
    _sessionStarting = true;
    final int chapter = _isOnline ? _chapterIndex : 0;
    try {
      final Map<String, dynamic> res = await widget.bridge.call(
        'bookshelf.session.start',
        <String, dynamic>{'book_id': id, 'chapter_index': chapter},
      );
      if (res['ok'] != true) return;
      final int sid = _int(res['session_id']);
      if (sid <= 0) return;
      if (_disposed) {
        unawaited(widget.bridge.call(
          'bookshelf.session.end',
          <String, dynamic>{'session_id': sid, 'chapter_index': chapter, 'seconds': 1},
        ));
        return;
      }
      _sessionId = sid;
      _sessionStartedAt = DateTime.now();
    } catch (_) {} finally {
      _sessionStarting = false;
    }
  }

  Future<void> _endSession() async {
    final int? sid = _sessionId;
    if (sid == null) return;
    _sessionId = null;
    final int seconds = DateTime.now().difference(_sessionStartedAt ?? DateTime.now()).inSeconds;
    final int chapter = _isOnline ? _chapterIndex : 0;
    try {
      await widget.bridge.call(
        'bookshelf.session.end',
        <String, dynamic>{
          'session_id': sid,
          'chapter_index': chapter,
          'seconds': seconds < 1 ? 1 : seconds,
        },
      );
    } catch (_) {}
  }

  // ---------------------------------------------------------------- 设置

  void _queueSettings(Map<String, dynamic> patch) {
    if (patch.isEmpty || _disposed) return;
    _pendingSettings.addAll(patch);
    _settingsTimer?.cancel();
    _settingsTimer = Timer(const Duration(milliseconds: 400), () {
      _settingsTimer = null;
      unawaited(_flushSettings());
    });
  }

  Future<void> _flushSettings() async {
    if (_pendingSettings.isEmpty) return;
    final Map<String, dynamic> patch = Map<String, dynamic>.of(_pendingSettings);
    _pendingSettings.clear();
    try {
      await widget.bridge.call('settings.update', patch);
    } catch (_) {}
    // v3.14：阅读设置改了同步写进统一配置文件。
    unawaited(ConfigStore.instance?.persist() ?? Future<void>.value());
  }

  /// 应用新的阅读配置（字号 / 行距 / 背景 / 翻页方式…），并重排分页。
  ///
  /// 排版类变更（字号 / 行距 / 字重 / 页边距…）对 EPUB / PDF 走 `setTypography`
  /// 即时生效，**不再重建整个 WebView**；只有文件本身变了才重建。
  Future<void> _applyConfig(ReaderConfig config) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await config.persist(prefs);
    // v3.14：阅读器配置立刻进统一配置文件（不等防抖，退出阅读页时也不怕丢）。
    unawaited(ConfigStore.instance?.persist() ?? Future<void>.value());
    final bool typographyChanged = config.fontSize != _config.fontSize ||
        config.lineHeight != _config.lineHeight ||
        config.paragraphSpacing != _config.paragraphSpacing ||
        config.fontWeight != _config.fontWeight ||
        config.alignment != _config.alignment ||
        config.firstLineIndent != _config.firstLineIndent ||
        config.fontId != _config.fontId ||
        config.marginLeft != _config.marginLeft ||
        config.marginRight != _config.marginRight ||
        config.marginTop != _config.marginTop ||
        config.marginBottom != _config.marginBottom;
    _config = config;
    _webTurnController?.duration = _webTransitionDuration;
    // 保持引擎侧的三项同步，避免设置页 / 其它入口读到旧值。
    _queueSettings(<String, dynamic>{
      'reader_theme': config.paletteId,
      'reader_font_size': config.fontSize,
      'reader_line_height': config.lineHeight,
    });
    _paginatorKey = '';
    _onlinePaginatorKey = '';
    if (_isLocalEpub || _isLocalPdf) {
      // 排版变更不重建 WebView（重建会重新解析整本 EPUB / PDF，卡好几秒）。
      if (typographyChanged) _applyEpubTypography();
    } else {
      _rebuildWebKeys();
    }
    _applyOrientation();
    setState(() {});
  }

  void _rebuildWebKeys() {
    if (_isLocalEpub) {
      _epubKey = GlobalKey<EpubReaderViewState>();
    }
    if (_isLocalPdf) {
      _pdfKey = GlobalKey<PdfReaderViewState>();
    }
  }

  void _applyOrientation() {
    switch (_config.orientation) {
      case ReaderOrientation.portrait:
        unawaited(SystemChrome.setPreferredOrientations(<DeviceOrientation>[
          DeviceOrientation.portraitUp,
          DeviceOrientation.portraitDown,
        ]));
      case ReaderOrientation.landscape:
        unawaited(SystemChrome.setPreferredOrientations(<DeviceOrientation>[
          DeviceOrientation.landscapeLeft,
          DeviceOrientation.landscapeRight,
        ]));
      case ReaderOrientation.auto:
        unawaited(SystemChrome.setPreferredOrientations(DeviceOrientation.values));
    }
  }

  /// 沉浸式：菜单隐藏时隐藏状态栏与导航栏；显示菜单时恢复。
  void _applySystemUi() {
    final bool immersive = _config.immersive && !_menuVisible;
    if (immersive) {
      unawaited(SystemChrome.setEnabledSystemUIMode(SystemUiMode.immersiveSticky));
      SystemChrome.setSystemUIOverlayStyle(const SystemUiOverlayStyle(
        statusBarColor: Colors.transparent,
        systemNavigationBarColor: Colors.transparent,
      ));
    } else {
      unawaited(SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual,
          overlays: SystemUiOverlay.values));
      SystemChrome.setSystemUIOverlayStyle(SystemUiOverlayStyle(
        statusBarColor: Colors.transparent,
        statusBarIconBrightness: _palette.isDark ? Brightness.light : Brightness.dark,
      ));
    }
  }

  void _restoreSystemUi() {
    unawaited(SystemChrome.setEnabledSystemUIMode(SystemUiMode.manual,
        overlays: SystemUiOverlay.values));
    unawaited(SystemChrome.setPreferredOrientations(DeviceOrientation.values));
  }

  void _toggleMenu() {
    setState(() => _menuVisible = !_menuVisible);
    _applySystemUi();
  }

  void _showMenu() {
    if (_menuVisible) return;
    setState(() => _menuVisible = true);
    _applySystemUi();
  }

  void _hideMenu() {
    if (!_menuVisible) return;
    setState(() => _menuVisible = false);
    _applySystemUi();
  }

  Future<void> _openSettings() async {
    final ReaderConfig? result = await showReaderSettingsSheet(
      context,
      config: ReaderConfig(
        pageTurn: _config.pageTurn,
        fontId: _config.fontId,
        paletteId: _config.paletteId,
        followSystem: _config.followSystem,
        fontSize: _config.fontSize,
        lineHeight: _config.lineHeight,
        paragraphSpacing: _config.paragraphSpacing,
        marginTop: _config.marginTop,
        marginBottom: _config.marginBottom,
        marginLeft: _config.marginLeft,
        marginRight: _config.marginRight,
        alignment: _config.alignment,
        firstLineIndent: _config.firstLineIndent,
        customBg: _config.customBg,
        customFg: _config.customFg,
        lightMode: _config.lightMode,
        brightness: _config.brightness,
        tapMode: _config.tapMode,
        autoSpeed: _config.autoSpeed,
        orientation: _config.orientation,
        immersive: _config.immersive,
        volumeKey: _config.volumeKey,
        pageAnimSpeed: _config.pageAnimSpeed,
        fontWeight: _config.fontWeight,
        header: _config.header,
        footer: _config.footer,
        clickActions: _config.clickActions,
      ),
      palette: _palette,
      // 按当前书籍格式决定「翻页方式」里哪几项可选（EPUB / PDF 置灰三项）。
      bookFormat: _isOnline ? 'online' : _format,
      // 导入新字体后重排一次分页，让新字体立刻作用在 TXT / 在线章节正文上。
      onFontImported: () {
        _paginatorKey = '';
        _onlinePaginatorKey = '';
        if (mounted) setState(() {});
      },
    );
    if (result != null && mounted) {
      await _applyConfig(result);
    }
  }

  // ---------------------------------------------------------------- 目录

  List<TocEntry> _buildTocEntries() {
    if (_isOnline) {
      if (_chapterTitles.isNotEmpty) {
        final List<TocEntry> onlineEntries = <TocEntry>[
          for (final MapEntry<int, String> entry in _chapterTitles.entries)
            TocEntry(index: entry.key, title: entry.value),
        ];
        onlineEntries.sort((TocEntry a, TocEntry b) => a.index.compareTo(b.index));
        return onlineEntries;
      }
      if (_totalChapters > 0) {
        return <TocEntry>[
          for (int i = 0; i < _totalChapters; i++)
            TocEntry(index: i, title: _chapterTitles[i] ?? '第 ${i + 1} 章'),
        ];
      }
      return <TocEntry>[TocEntry(index: _chapterIndex, title: _currentChapterLabel)];
    }
    if (_isLocalEpub) {
      return _epubToc;
    }
    if (_isLocalTxt && _txtChapters.isNotEmpty) {
      final TxtPaginator? p = _paginator;
      return <TocEntry>[
        for (final TxtChapter chapter in _txtChapters)
          TocEntry(
            index: chapter.index,
            title: chapter.title,
            volume: chapter.volume,
            pageIndex: p?.getPageForOffset(chapter.end) ?? -1,
          ),
      ];
    }
    return <TocEntry>[];
  }

  List<TocEntry> _epubToc = <TocEntry>[];

  /// EPUB 目录：用 `book.locations` / spine 生成（epub.js 的 `book.navigation.toc`），
  /// 取不到时按 spine 长度给一份「第 N 节」占位目录，保证目录可用。
  Future<void> _loadEpubToc() async {
    if (_epubToc.isNotEmpty) return;
    final EpubReaderViewState? state = _epubKey.currentState;
    if (state == null) return;
    try {
      final List<TocEntry> entries = await state.loadTocEntries();
      if (entries.isEmpty) return;
      if (!mounted) return;
      // 目录标题按「作用于目录标题」的规则替换。
      final List<TocEntry> replaced = <TocEntry>[];
      for (final TocEntry entry in entries) {
        replaced.add(TocEntry(
          index: entry.index,
          title: await _applyRules(entry.title, isTitle: true),
          volume: entry.volume,
          pageIndex: entry.pageIndex,
          locator: entry.locator,
        ));
      }
      if (!mounted) return;
      setState(() => _epubToc = replaced);
    } catch (_) {
      // 取不到目录时保持空列表（界面上显示「目录为空」）。
    }
  }

  Future<void> _openToc() async {
    if (_isLocalEpub) await _loadEpubToc();
    final List<TocEntry> entries = _buildTocEntries();
    final int? picked = await showTocSheet(
      context,
      entries: entries,
      current: _isLocalTxt ? _currentTxtChapterIndex() : _chapterIndex,
      palette: _palette,
      title: _headerTitle,
      loading: _tocLoading,
      canSearch: entries.isNotEmpty,
    );
    if (picked == null || !mounted) return;
    if (_isOnline) {
      await _goChapter(picked - _chapterIndex);
    } else if (_isLocalEpub) {
      // EPUB：按目录项的章节地址跳过去（v3.7）。
      final EpubReaderViewState? state = _epubKey.currentState;
      String locator = '';
      for (final TocEntry entry in entries) {
        if (entry.index == picked) {
          locator = entry.locator;
          break;
        }
      }
      if (state != null && locator.isNotEmpty) {
        unawaited(state.goToCfi(locator));
      }
    } else if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      if (p == null || p.pageCount == 0) return;
      final TxtChapter chapter = _txtChapters.firstWhere(
        (TxtChapter c) => c.index == picked,
        orElse: () => _txtChapters.first,
      );
      final int page = p.getPageForOffset(chapter.end);
      setState(() {
        _pageIndex = page;
        _pendingAnchor = p.pageAt(page).start;
        _txtOffset = p.pageAt(page).start;
      });
      _scheduleProgress(_currentProgressParams());
    }
  }

  int _currentTxtChapterIndex() {
    if (_txtChapters.isEmpty) return 0;
    final int offset = _paginator?.pageAt(_pageIndex).start ?? 0;
    return chapterIndexOf(_txtChapters, offset);
  }

  // ---------------------------------------------------------------- 书签

  bool _bookmarkExists() {
    final int page = _progressPageInfo().page;
    for (final Bookmark bookmark in _bookmarkList) {
      if (bookmark.pageIndex == page &&
          bookmark.chapterIndex == (_isOnline ? _chapterIndex : _currentTxtChapterIndex()) &&
          bookmark.offset == _currentOffset()) {
        return true;
      }
    }
    return false;
  }

  Future<void> _toggleBookmark() async {
    final _PageInfo info = _progressPageInfo();
    final int offset = _currentOffset();
    if (_bookmarkExists()) {
      _bookmarkList =
          _bookmarkList.where((Bookmark b) => b.offset != offset || b.pageIndex != info.page).toList();
      _showSnack('已移除书签');
    } else {
      final String stamp = _formatStamp();
      final Bookmark bookmark = Bookmark(
        id: '${_bookmarkKey}|${info.page}|$offset',
        title: _bookTitle.isEmpty ? _headerTitle : _bookTitle,
        pageIndex: info.page,
        totalPages: info.total,
        offset: offset,
        chapterIndex: _isOnline ? _chapterIndex : _currentTxtChapterIndex(),
        chapterTitle: _currentChapterLabel,
        summary: _summaryText(),
        percent: info.percent,
        time: stamp,
      );
      final Bookmark? added = BookmarkStore.upsert(_bookmarkList, bookmark);
      if (added != null) _showSnack('已添加书签');
    }
    try {
      await _bookmarks.save(_bookmarkKey, _bookmarkList);
    } catch (_) {
      _showSnack('书签保存失败');
    }
  }

  Future<void> _openBookmarks() async {
    final List<Bookmark> list = _bookmarkList.toList(growable: true).reversed.toList();
    if (list.isEmpty) {
      _showSnack('还没有书签，长按正文或点中间区域添加');
      return;
    }
    final int? picked = await showModalBottomSheet<int>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _BookmarkSheet(
        bookmarks: list,
        palette: _palette,
      ),
    );
    if (picked == null || !mounted) return;
    final Bookmark bookmark = list[picked];
    _jumpToBookmark(bookmark);
  }

  void _jumpToBookmark(Bookmark bookmark) {
    if (_isOnline) {
      unawaited(_goChapter(bookmark.chapterIndex - _chapterIndex));
      _pendingScrollPercent = bookmark.percent > 0 ? bookmark.percent : 0;
    } else if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      if (p == null || p.pageCount == 0) return;
      final int page = bookmark.offset > 0 ? p.getPageForOffset(bookmark.offset) : bookmark.pageIndex;
      setState(() {
        _pageIndex = page;
        _pendingAnchor = p.pageAt(page).start;
        _txtOffset = p.pageAt(page).start;
      });
    }
    _scheduleProgress(_currentProgressParams(), immediate: true);
  }

  int _currentOffset() {
    if (_isOnline) return (_chapterPercent * _chapterContent.length).round();
    if (_isLocalTxt) return _paginator?.pageAt(_pageIndex).start ?? _txtOffset;
    return _txtOffset;
  }

  String _summaryText() {
    final String source = _isOnline
        ? _chapterContent
        : (_isLocalTxt ? _paginator?.pageText(_pageIndex) ?? '' : '');
    final String clean = source.replaceAll(RegExp(r'\s+'), ' ').trim();
    if (clean.length <= 60) return clean;
    return '${clean.substring(0, 60)}…';
  }

  // ---------------------------------------------------------------- 进度面板

  _PageInfo _progressPageInfo() {
    if (_isOnline) {
      return _PageInfo(
        page: _chapterIndex + 1,
        total: _totalChapters,
        percent: _totalChapters > 0
            ? (_chapterIndex + _chapterPercent) / _totalChapters
            : _chapterPercent,
      );
    }
    if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      final int total = p?.pageCount ?? 0;
      final int page = p == null ? 1 : _pageIndex + 1;
      final double percent = total > 0 ? (_pageIndex + 1) / total : 0;
      return _PageInfo(page: page, total: total, percent: percent);
    }
    if (_isLocalEpub) {
      final ReaderLocation? loc = _epubLocation;
      return _PageInfo(
        page: (loc?.page ?? 0) + 1,
        total: loc?.totalPages ?? 0,
        percent: loc?.percent ?? 0,
      );
    }
    if (_isLocalPdf) {
      final ReaderLocation? loc = _pdfLocation;
      final int page = loc?.page ?? _initialPage;
      final int total = loc?.totalPages ?? 0;
      return _PageInfo(
        page: page,
        total: total,
        percent: total > 0 ? page / total : (loc?.percent ?? 0),
      );
    }
    return const _PageInfo(page: 1, total: 0, percent: 0);
  }

  ReaderProgressInfo _progressInfo() {
    final _PageInfo info = _progressPageInfo();
    return ReaderProgressInfo(
      currentPage: info.page,
      totalPages: info.total,
      percent: info.percent,
      chapterLabel: _currentChapterLabel,
      time: _formatClock(),
      battery: _battery,
    );
  }

  Future<void> _openProgress() async {
    await showProgressSheet(
      context,
      info: _progressInfo(),
      palette: _palette,
      onSeek: (double percent) {
        _seekToPercent(percent);
      },
    );
  }

  void _seekToPercent(double percent) {
    if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      if (p == null || p.pageCount == 0) return;
      final int offset = (percent * _fullText.length).round().clamp(0, _fullText.length);
      final int page = p.getPageForOffset(offset);
      setState(() {
        _pageIndex = page;
        _pendingAnchor = p.pageAt(page).start;
        _txtOffset = p.pageAt(page).start;
      });
    } else if (_isOnline) {
      if (_totalChapters > 0) {
        final double clamped = percent.clamp(0.0, 1.0);
        final int chapter = (clamped * _totalChapters).floor();
        final double within = clamped * _totalChapters - chapter;
        unawaited(_goChapter(chapter - _chapterIndex));
        _pendingScrollPercent = within.clamp(0.0, 1.0);
      } else {
        _pendingScrollPercent = percent.clamp(0.0, 1.0);
        _hasPendingScroll = true;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (!mounted || !_scrollController.hasClients) return;
          final double max = _scrollController.position.maxScrollExtent;
          _scrollController.animateTo((_pendingScrollPercent * max).clamp(0.0, max),
              duration: const Duration(milliseconds: 300), curve: Curves.easeOut);
        });
      }
    } else if (_isLocalEpub) {
      // EPUB：按整本百分比换算 CFI 跳转（定位表还没生成时按章节估算）。
      final EpubReaderViewState? state = _epubKey.currentState;
      if (state != null) {
        unawaited(state.goToPercent(percent.clamp(0.0, 1.0).toDouble()));
      }
    } else if (_isLocalPdf) {
      // PDF：按整本百分比换算页码跳转。
      final PdfReaderViewState? state = _pdfKey.currentState;
      if (state != null) {
        unawaited(state.goToPercent(percent.clamp(0.0, 1.0).toDouble()));
      }
    }
    _scheduleProgress(_currentProgressParams());
  }

  // ---------------------------------------------------------------- 选文操作

  /// 选区弹出菜单（复制 / 全选 / 分享 / 加入书签 / 搜索）。
  ///
  /// 用 [SelectionArea.contextMenuBuilder] 替换默认工具条：开源阅读的选文操作
  /// 比系统默认多「加入书签」「搜索」，需要自己接管工具条内容。
  /// 选中的文字由 [SelectionArea.onSelectionChanged] 记录到 [_selectedText]。
  Widget _selectionMenuBuilder(
    BuildContext context,
    SelectableRegionState selectableRegionState,
  ) {
    final TextSelectionToolbarAnchors anchors = selectableRegionState.contextMenuAnchors;
    final List<ContextMenuButtonItem> defaults =
        selectableRegionState.contextMenuButtonItems.toList(growable: true);
    // 系统默认的「复制 / 全选 / 分享」照旧，阅读器自己补两项。
    final List<ContextMenuButtonItem> all = <ContextMenuButtonItem>[
      ...defaults,
      ContextMenuButtonItem(
        label: '加入书签',
        onPressed: () => unawaited(_toggleBookmark()),
      ),
      // v3.13 AC10：选文「搜索」改成书内搜索（与开源阅读一致）；书源搜索保留为独立按钮（仅在线书）。
      ContextMenuButtonItem(
        label: '书中搜索',
        onPressed: () => unawaited(_searchSelectedInBook(_selectedText)),
      ),
      if (_isOnline)
        ContextMenuButtonItem(
          label: '书源搜索',
          onPressed: () => unawaited(_searchKeyword(_selectedText)),
        ),
    ];
    return TextSelectionToolbar(
      anchorAbove: anchors.primaryAnchor,
      anchorBelow: anchors.secondaryAnchor ?? anchors.primaryAnchor,
      children: <Widget>[
        for (final ContextMenuButtonItem item in all) _selectionButton(item),
      ],
    );
  }

  /// 选区工具条按钮：用文字标签渲染，深浅色跟随阅读界面。
  Widget _selectionButton(ContextMenuButtonItem item) {
    return TextButton(
      onPressed: item.onPressed,
      child: Text(item.label ?? '', style: const TextStyle(fontSize: 13)),
    );
  }

  /// v3.13 AC10：选中文字后在书内搜（TXT 整本 / 在线书整本 / EPUB 整本 / PDF 全书各页）。
  Future<void> _searchSelectedInBook(String text) async {
    final String word = text.trim();
    if (word.isEmpty) {
      _showSnack('没有可搜索的内容');
      return;
    }
    final List<BookSearchHit> hits = await _runBookSearch(word);
    if (!mounted) return;
    if (hits.isEmpty) {
      _showSnack('没搜到相关内容');
      return;
    }
    await _showSearchResults(hits);
  }

  Future<void> _searchKeyword(String keyword) async {
    final String word = keyword.trim().split(RegExp(r'\s+')).first;
    if (word.isEmpty) {
      _showSnack('没有可搜索的内容');
      return;
    }
    if (!_isOnline) {
      _showSnack('只有在线书可以按书源搜索');
      return;
    }
    _showSnack('正在书源中搜索「$word」…');
    try {
      final Map<String, dynamic> res = await widget.bridge.call(
        'sources.search',
        <String, dynamic>{'source_id': _sourceId, 'keyword': word},
      );
      if (!mounted) return;
      if (res['ok'] == true) {
        final int count = res['items'] is List ? (res['items'] as List).length : 0;
        _showSnack(count > 0 ? '书源搜到 $count 本相关书' : '书源里没搜到「$word」');
      } else {
        _showSnack('搜索失败：${res['error'] ?? '未知错误'}');
      }
    } catch (error) {
      if (mounted) _showSnack('搜索失败：$error');
    }
  }

  Future<void> _shareText(String text) async {
    final String content = text.trim();
    if (content.isEmpty) {
      _showSnack('没有可分享的内容');
      return;
    }
    final String snippet = content.length > 300 ? '${content.substring(0, 300)}…' : content;
    final String title = _bookTitle.isNotEmpty ? _bookTitle : _headerTitle;
    await Clipboard.setData(ClipboardData(text: snippet));
    _showSnack('「$title」的选中内容已复制到剪贴板');
  }

  // ---------------------------------------------------------------- TTS

  /// 取当前朗读范围的正文（在线取当前章、TXT 取整本、EPUB / PDF 取当前节 / 页）。
  Future<String> _ttsScopeText() async {
    if (_isOnline) return _chapterContent.trim();
    if (_isLocalTxt) return _fullText.trim();
    final String? text = _isLocalEpub
        ? await _epubKey.currentState?.currentText()
        : await _pdfKey.currentState?.currentText();
    return (text ?? '').trim();
  }

  /// 开始（或重新开始）朗读：从 [paragraphIndex] 段起整章读下去。
  ///
  /// [paragraphIndex] 为 -1 表示从头（默认）；点正文某段时用该段的段序。
  Future<void> _startTts({int paragraphIndex = -1}) async {
    if (_isOnline && _chapterLoading) return;
    final TtsService tts = TtsService.instance;
    String text = await _ttsScopeText();
    if (text.isEmpty) {
      final String scope = _isLocalEpub ? '节' : (_isLocalPdf ? '页' : '章');
      _showSnack('当前$scope没有可朗读的正文');
      return;
    }
    await tts.setRate(_ttsRate);
    tts.setAutoNext(_ttsAutoNext);
    if (_ttsVoice.isNotEmpty) {
      await tts.setVoice(_ttsVoice, locale: _ttsVoiceLocale);
    }
    if (_disposed || !mounted) return;
    TtsService.instance.setChapterHandlers(
      onNext: () => _ttsGoChapter(1),
      onPrev: () => _ttsGoChapter(-1),
    );

    final int scopeIndex = _isOnline ? _chapterIndex : 0;
    final String scopeTitle = _ttsChapterTitle();
    final TtsItem item = TtsItem(
      chapterIndex: scopeIndex,
      title: scopeTitle,
      text: text,
      bookTitle: _bookTitle,
    );
    final List<TtsParagraph> paragraphs = splitTtsParagraphs(text);

    await tts.speakQueue(
      <TtsItem>[item],
      autoNext: _ttsAutoNext,
      paragraphs: paragraphs,
      startParagraph:
          paragraphIndex >= 0 ? paragraphIndex : _ttsStartParagraphIndex(paragraphs),
      onChapterEnd: _ttsLoadNextChapter,
      onParagraph: _onTtsParagraph,
    );
  }

  /// 没指定段序时，从「眼前这一段」开始读（照开源阅读：不在书首从头念）。
  ///
  /// 分页模式（TXT / 在线）用分页器「当前页对应的字符偏移」；上下滚动模式
  /// 拿不到行位置，按已滚比例估算。
  int _ttsStartParagraphIndex(List<TtsParagraph> paragraphs) {
    if (paragraphs.isEmpty) return 0;
    int offset = 0;
    if (_isLocalTxt && !_scrollMode) {
      final TxtPaginator? paginator = _paginator;
      if (paginator != null && paginator.pageCount > 0) {
        final int page = _pageIndex < 0
            ? 0
            : (_pageIndex >= paginator.pageCount
                ? paginator.pageCount - 1
                : _pageIndex);
        offset = paginator.pageAt(page).start;
      }
    } else if (_isOnline && _onlinePaginator != null &&
        _onlinePaginator!.pageCount > 0) {
      // 在线书分页模式：听书起点改用「页码对应的字符偏移」（不再按滚动比例估算）。
      final TxtPaginator paginator = _onlinePaginator!;
      final int page = _onlinePageIndex < 0
          ? 0
          : (_onlinePageIndex >= paginator.pageCount
              ? paginator.pageCount - 1
              : _onlinePageIndex);
      offset = paginator.pageAt(page).start;
    } else {
      final ScrollPosition? pos =
          _scrollController.hasClients ? _scrollController.position : null;
      if (pos != null && pos.maxScrollExtent > 0) {
        final int len = _isLocalTxt ? _fullText.length : _chapterContent.length;
        offset = (pos.pixels / pos.maxScrollExtent * len).round().clamp(0, len);
      }
    }
    int index = 0;
    for (int i = 0; i < paragraphs.length; i++) {
      if (paragraphs[i].startOffset <= offset) {
        index = i;
      } else {
        break;
      }
    }
    return index;
  }

  /// 朗读中的章节标题（与 [TtsItem.bookTitle] 分开，通知栏拼成「书名 · 章节名」）。
  String _ttsChapterTitle() {
    if (_isOnline) return _chapterTitle;
    if (_isLocalTxt) return _currentChapterLabel;
    // EPUB / PDF 按节 / 页朗读，标题用书名。
    return _bookTitle.isEmpty ? '正文' : _bookTitle;
  }

  /// 段落变化回调：TXT / 在线改字色（重绘正文），EPUB / PDF 调 JS 高亮。
  void _onTtsParagraph(TtsParagraph paragraph) {
    _ttsHighlight(paragraph);
    _followTtsParagraph(paragraph);
    if (mounted) setState(() {});
  }

  /// 分页模式：朗读跑到别的页就自动翻过去，让高亮段落始终在眼前。
  ///
  /// TXT 与在线书（分页模式）都按「段落偏移 → 页码」定位，上下滚动模式不走这里。
  void _followTtsParagraph(TtsParagraph paragraph) {
    if (_scrollMode) return;
    if (_isLocalTxt) {
      final TxtPaginator? paginator = _paginator;
      if (paginator == null || paginator.pageCount == 0) return;
      final int page = paginator.getPageForOffset(paragraph.startOffset);
      if (page < 0 || page == _pageIndex) return;
      _turnDirection = page > _pageIndex ? 1 : -1;
      setState(() => _pageIndex = page);
      return;
    }
    if (_isOnline) {
      final TxtPaginator? paginator = _onlinePaginator;
      if (paginator == null || paginator.pageCount == 0) return;
      final int page = paginator.getPageForOffset(paragraph.startOffset);
      if (page < 0 || page == _onlinePageIndex) return;
      _turnDirection = page > _onlinePageIndex ? 1 : -1;
      setState(() {
        _onlinePageIndex = page;
        _chapterPercent = (page + 1) / paginator.pageCount;
      });
    }
  }

  /// 把当前朗读段落映射成正文里的强调色区间并渲染。
  ///
  /// TXT / 在线：算出该段落在**当前页 / 章文本**里的字符区间，交给 [ReaderText] 换字色；
  /// EPUB / PDF：调 JS `highlightParagraph`（定位失败时降级整节 / 整页并提示一次）。
  void _ttsHighlight(TtsParagraph? paragraph) {
    final TtsService tts = TtsService.instance;
    final TtsParagraph? target = paragraph ?? tts.highlightedParagraph;
    if (target == null) {
      // 暂停 / 停止 / 手动翻页：清掉高亮。
      _clearWebTtsHighlight();
      return;
    }
    if (_isLocalEpub || _isLocalPdf) {
      unawaited(_highlightWebParagraph(target));
      return;
    }
    // TXT / 在线自绘：区间由 ReaderText 在 build 时算（读 [TtsService.currentParagraph]）。
  }

  /// 暂停 / 停止 / 手动翻页时清除 EPUB / PDF 的 JS 高亮。
  void _clearWebTtsHighlight() {
    if (!_isLocalEpub && !_isLocalPdf) return;
    if (_isLocalEpub) {
      unawaited(_epubKey.currentState?.highlightParagraph('', accentColorHex: '') ??
          Future<bool>.value(false));
    } else {
      unawaited(_pdfKey.currentState?.highlightParagraph('', accentColorHex: '') ??
          Future<bool>.value(false));
    }
  }

  /// EPUB / PDF 的 JS 高亮：把当前段文字包一层强调色；找不到时降级并提示一次。
  Future<void> _highlightWebParagraph(TtsParagraph paragraph) async {
    final String accent = _ttsAccentHex();
    final String text = paragraph.text;
    final bool ok = _isLocalEpub
        ? await _epubKey.currentState?.highlightParagraph(text, accentColorHex: accent) ?? false
        : await _pdfKey.currentState?.highlightParagraph(text, accentColorHex: accent) ??
            false;
    if (ok) return;
    // 定位失败（跨页 / 跨节 / 渲染还没跟上）：提示一次，然后继续朗读不阻断。
    final String scope = _isLocalEpub ? '节' : '页';
    if (!_ttsHighlightFallbackShown) {
      _ttsHighlightFallbackShown = true;
      if (mounted) _showSnack('这段文字没在这一$scope里定位到，已按整$scope高亮');
    }
  }

  /// 强调色的十六进制（深浅底各自取一组，保证看得清）。
  String _ttsAccentHex() => _palette.isDark ? '#6FD6FF' : '#1A5FB4';

  /// 点正文任意段：从该段开始朗读并继续整章。
  ///
  /// [localOffset] 是点击落在正文里的字符偏移（TXT / 在线）；EPUB / PDF 没有字符偏移，
  /// 由调用方先取到点击位置所在的段落文本再传 [paragraphText]。
  void _ttsTapParagraph({int? localOffset, String? paragraphText}) {
    final TtsService tts = TtsService.instance;
    final TtsParagraph? current = tts.currentParagraph;
    // 把点击位置换算成「段序」：用当前范围正文逐段比对。
    final int target = _paragraphIndexAt(localOffset, paragraphText, current);
    if (tts.isIdle) {
      unawaited(_startTts(paragraphIndex: target));
    } else {
      tts.startFromParagraph(target);
    }
  }

  /// 把正文里的字符偏移 / 段落文本换算成段序（找不到时退回当前段）。
  int _paragraphIndexAt(int? offset, String? text, TtsParagraph? current) {
    final int fallback = current?.index ?? 0;
    if (offset == null && text == null) return fallback;
    // 段落列表由 TtsService 持有；这里按段文本比对（段文本是 trim 后的原文行）。
    final TtsParagraph? target =
        (text == null || text.isEmpty) ? null : _findParagraphByText(text);
    if (target != null) return target.index;
    if (offset != null) {
      final int index = _findParagraphByOffset(offset);
      if (index >= 0) return index;
    }
    return fallback;
  }

  /// 按文本找到段落（在当前朗读范围的正文里逐段比对）。
  TtsParagraph? _findParagraphByText(String text) {
    final TtsItem? item = TtsService.instance.currentChapter;
    if (item == null) return null;
    final String needle = text.replaceAll(RegExp(r'\s+'), '').trim();
    if (needle.isEmpty) return null;
    final List<TtsParagraph> paragraphs = splitTtsParagraphs(item.text);
    for (final TtsParagraph p in paragraphs) {
      if (p.text.replaceAll(RegExp(r'\s+'), '').trim() == needle) return p;
    }
    return null;
  }

  /// 按字符偏移找到段落序号（在当前朗读范围的正文里）。
  int _findParagraphByOffset(int offset) {
    final TtsItem? item = TtsService.instance.currentChapter;
    if (item == null) return -1;
    final List<TtsParagraph> paragraphs = splitTtsParagraphs(item.text);
    for (int i = 0; i < paragraphs.length; i++) {
      final TtsParagraph p = paragraphs[i];
      if (offset >= p.startOffset && offset < p.endOffset) return i;
    }
    return -1;
  }

  /// EPUB / PDF 翻页 / 切章时清除旧高亮（照开源阅读行为）。
  void _ttsClearHighlight() {
    final TtsService tts = TtsService.instance;
    tts.clearHighlight();
    _clearWebTtsHighlight();
    if (mounted) setState(() {});
  }

  /// EPUB 听书：翻到下一节并取该节文字。
  Future<String> _advanceEpubAndRead() async {
    final EpubReaderViewState? state = _epubKey.currentState;
    if (state == null) return '';
    await state.nextPage();
    // 页面切换需要一点时间渲染，等 relocated 事件落定后再取文本。
    await Future<void>.delayed(const Duration(milliseconds: 600));
    if (_disposed) return '';
    try {
      return await state.currentText();
    } catch (_) {
      return '';
    }
  }

  /// PDF 听书：翻到下一页并取该页文字。
  Future<String> _advancePdfAndRead() async {
    final PdfReaderViewState? state = _pdfKey.currentState;
    if (state == null) return '';
    await state.nextPage();
    await Future<void>.delayed(const Duration(milliseconds: 800));
    if (_disposed) return '';
    try {
      return await state.currentText();
    } catch (_) {
      return '';
    }
  }

  Future<TtsItem?> _ttsLoadNextChapter(int finishedIndex, TtsItem finished) async {
    if (_disposed) return null;
    final TtsService tts = TtsService.instance;
    if (tts.state != TtsState.speaking || !tts.autoNext) return null;
    // 在线书：取下一章正文；本地 TXT 整本可读不需要切章；EPUB / PDF 翻到下一节 / 页。
    String nextText = '';
    if (_isOnline) {
      final int nextIndex = finishedIndex + 1;
      if (_totalChapters > 0 && nextIndex >= _totalChapters) return null;
      if (_chapterNextUrl.isEmpty) return null;
      final _ChapterData? data = await _fetchChapter(nextIndex, chapterUrl: _chapterNextUrl);
      if (data == null || _disposed || !mounted) return null;
      if (tts.state != TtsState.speaking || !tts.autoNext) return null;
      _progressTimer?.cancel();
      _progressTimer = null;
      _pendingProgress = null;
      _applyChapter(data, scrollPercent: 0);
      _scheduleProgress(_onlineProgressParams(), immediate: true);
      nextText = data.content.trim();
      if (nextText.isEmpty) return null;
      return TtsItem(
        chapterIndex: data.index,
        title: data.title,
        text: nextText,
        bookTitle: _bookTitle,
      );
    }
    if (_isLocalTxt) return null; // 整本一个范围，读完即结束
    // EPUB / PDF：翻到下一节 / 页再取文字（TtsService 读完最后一段会调到这里）。
    final String scope = _isLocalEpub ? '节' : '页';
    final String text = _isLocalEpub ? await _advanceEpubAndRead() : await _advancePdfAndRead();
    if (_disposed || text.trim().isEmpty) return null;
    if (tts.state != TtsState.speaking) return null;
    _showSnack('已自动翻到下一$scope');
    return TtsItem(
      chapterIndex: 0,
      title: _ttsChapterTitle(),
      text: text.trim(),
      bookTitle: _bookTitle,
    );
  }

  /// 朗读暂停 / 继续（播放面板与九宫格共用）。
  Future<void> _ttsPauseResume() async {
    final TtsService tts = TtsService.instance;
    if (tts.state == TtsState.speaking) {
      await tts.pause();
    } else if (tts.state == TtsState.paused) {
      await tts.resume();
    } else {
      unawaited(_startTts());
    }
    _ttsClearHighlight();
  }

  /// 朗读停止（播放面板「停止」按钮 / 播放面板的停止）。
  Future<void> _ttsStop() async {
    await TtsService.instance.stop();
    _ttsClearHighlight();
  }

  /// 朗读上一段 / 下一段（播放面板与九宫格共用）。
  Future<void> _ttsStepParagraph(int delta) async {
    final TtsService tts = TtsService.instance;
    if (tts.isIdle) {
      unawaited(_startTts());
      return;
    }
    if (delta < 0) {
      await tts.paragraphPrev();
    } else {
      await tts.paragraphNext();
    }
  }

  /// 朗读上一章 / 下一章（播放面板与通知栏共用）。
  Future<void> _ttsGoChapter(int delta) async {
    if (_disposed) return;
    final TtsService tts = TtsService.instance;
    _ttsClearHighlight();
    if (_isOnline) {
      await _goChapter(delta);
      // 在线书切章后重新从该章第一段读起。
      if (!tts.isIdle) {
        unawaited(_startTts());
      }
      return;
    }
    if (delta >= 0) {
      _nextPage();
    } else {
      _prevPage();
    }
    // 本地书翻页后从新页第一段续读（TXT 整本一个范围，直接续读即可）。
    if (!tts.isIdle && !_isLocalTxt) {
      unawaited(_startTts());
    }
  }

  // ---------------------------------------------------------------- 自动阅读

  void _toggleAuto() {
    if (_autoPlaying) {
      _autoTimer?.cancel();
      _autoTimer = null;
      _autoPlaying = false;
      if (mounted) setState(() {});
      return;
    }
    _autoPlaying = true;
    final double speed = _config.autoSpeed.clamp(ReaderConfig.minAutoSpeed, ReaderConfig.maxAutoSpeed);
    final Duration interval = Duration(milliseconds: (60000.0 / speed).round());
    _autoTimer = Timer.periodic(interval, (_) => _autoStep());
    if (mounted) setState(() {});
  }

  void _autoStep() {
    if (!_autoPlaying || _disposed) return;
    // 翻页动画还没播完就等它播完，自动阅读才不算「抢翻页」。
    if (!_pageTurnDone) return;
    if (!_nextPage()) {
      _autoTimer?.cancel();
      _autoTimer = null;
      _autoPlaying = false;
      if (mounted) setState(() {});
      _showSnack('已经到最后一页了');
      return;
    }
  }

  void _pauseAuto() {
    if (!_autoPlaying) return;
    _autoTimer?.cancel();
    _autoTimer = null;
    _autoPlaying = false;
    if (mounted) setState(() {});
  }

  // ---------------------------------------------------------------- 翻页

  void _turnTxtPage(int delta) {
    final TxtPaginator? p = _paginator;
    if (p == null || p.pageCount == 0) return;
    final int next = _pageIndex + delta;
    if (next < 0 || next >= p.pageCount) return;
    setState(() {
      _turnDirection = delta >= 0 ? 1 : -1;
      _pageIndex = next;
      _pendingAnchor = p.pageAt(next).start;
      _txtOffset = p.pageAt(next).start;
      // 翻页动画开始：先置未播完，`onPageTurned` 回来再置位。
      _pageTurnDone = false;
    });
    _scheduleProgress(_currentProgressParams());
  }

  bool _prevPage() {
    // 手动翻页：清掉听书高亮（照开源阅读行为：翻页不留上一段的高亮）。
    _ttsClearHighlight();
    if (_isOnline) {
      // 分页模式：章内先翻页，翻到章首才切上一章。
      if (_onlinePaginator != null) {
        final bool turned = _turnOnlinePage(-1);
        if (!turned && _canGoPrev) unawaited(_goChapter(-1));
        return turned || _canGoPrev;
      }
      if (_canGoPrev) unawaited(_goChapter(-1));
      return _canGoPrev;
    }
    if (_isLocalTxt) {
      final int page = _pageIndex;
      _turnTxtPage(-1);
      return page != _pageIndex;
    }
    if (_isLocalEpub || _isLocalPdf) {
      // 按钮 / 滑动 / 音量键都走过渡层，动画结束后才真正翻页。
      _pageTurnDone = false;
      unawaited(_webPrevPage());
      return true;
    }
    return false;
  }

  bool _nextPage() {
    // 手动翻页：清掉听书高亮（照开源阅读行为：翻页不留上一段的高亮）。
    _ttsClearHighlight();
    if (_isOnline) {
      // 分页模式：章内先翻页，翻到章尾才切下一章。
      if (_onlinePaginator != null) {
        final bool turned = _turnOnlinePage(1);
        if (!turned && _canGoNext) unawaited(_goChapter(1));
        return turned || _canGoNext;
      }
      if (_canGoNext) unawaited(_goChapter(1));
      return _canGoNext;
    }
    if (_isLocalTxt) {
      final int page = _pageIndex;
      _turnTxtPage(1);
      return page != _pageIndex;
    }
    if (_isLocalEpub || _isLocalPdf) {
      _pageTurnDone = false;
      unawaited(_webNextPage());
      return true;
    }
    return false;
  }

  /// 在线书分页模式的章内翻页：到章首 / 章尾时返回 `false`，由调用方切章。
  bool _turnOnlinePage(int delta) {
    final TxtPaginator? p = _onlinePaginator;
    if (p == null || p.pageCount == 0) return false;
    final int next = _onlinePageIndex + delta;
    if (next < 0 || next >= p.pageCount) return false;
    setState(() {
      _turnDirection = delta >= 0 ? 1 : -1;
      _onlinePageIndex = next;
      _pageTurnDone = false;
      // 章内进度跟着页码走（不再靠滚动比例估算）。
      _chapterPercent = (next + 1) / p.pageCount;
    });
    _scheduleProgress(_onlineProgressParams());
    return true;
  }

  void _onEpubProgress(ReaderLocation loc) {
    if (_disposed) return;
    if (mounted) setState(() {
      _epubLocation = loc;
      // 网页已经翻到新页（动画的结束由 _webTurn 自己收尾）。
      _pageTurnDone = true;
    });
    _scheduleProgress(_currentProgressParams());
  }

  void _onPdfProgress(ReaderLocation loc) {
    if (_disposed) return;
    if (mounted) setState(() {
      _pdfLocation = loc;
      _pageTurnDone = true;
    });
    _scheduleProgress(_currentProgressParams());
  }

  void _ensureTxtPaginator(double width, double height, TextStyle style) {
    final String key =
        '${width.toStringAsFixed(1)}|${height.toStringAsFixed(1)}|${style.fontSize}|${style.height}';
    if (_paginatorKey == key && _paginator != null) return;

    int anchor;
    if (_pendingAnchor != null) {
      anchor = _pendingAnchor!;
    } else if (_paginator != null && _paginator!.pageCount > 0) {
      anchor = _paginator!.pageAt(_pageIndex).start;
    } else {
      anchor = _initialTxtOffset;
    }

    _paginator = TxtPaginator.paginate(
      text: _fullText,
      width: width,
      height: height,
      style: style,
    );
    _paginatorKey = key;
    _pendingAnchor = null;
    _pageIndex = _paginator!.pageCount == 0 ? 0 : _paginator!.getPageForOffset(anchor);
    if (_pageIndex >= _paginator!.pageCount && _paginator!.pageCount > 0) {
      _pageIndex = _paginator!.pageCount - 1;
    }
    if (!_paginationRefreshScheduled) {
      _paginationRefreshScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _paginationRefreshScheduled = false;
        if (mounted && !_disposed) setState(() {});
      });
    }
  }

  // ---------------------------------------------------------------- 音量键

  void _onKeyEvent(RawKeyEvent event) {
    onKey(event);
  }

  @override
  void onKey(RawKeyEvent event) {
    if (event is! RawKeyDownEvent) return;
    if (!_config.volumeKey) return;
    final bool down = event.logicalKey == LogicalKeyboardKey.audioVolumeDown;
    final bool up = event.logicalKey == LogicalKeyboardKey.audioVolumeUp;
    if (!down && !up) return;
    if (_scrollMode) {
      final double max = _scrollController.hasClients
          ? _scrollController.position.maxScrollExtent
          : 0;
      final double step = max * 0.25 + 80;
      if (_scrollController.hasClients) {
        final double next = (up
                ? _scrollController.offset + step
                : _scrollController.offset - step)
            .clamp(0.0, max);
        _scrollController.animateTo(next,
            duration: const Duration(milliseconds: 220), curve: Curves.easeOut);
      }
      return;
    }
    if (up) {
      _nextPage();
    } else {
      _prevPage();
    }
  }

  // ---------------------------------------------------------------- 界面

  TextStyle _textStyle() => TextStyle(
        inherit: false,
        fontSize: _config.fontSize,
        height: _config.lineHeight,
        color: _foreground,
        fontWeight: fontWeightFor(_config.fontWeight),
        letterSpacing: 0,
      );

  /// 挖孔 / 刘海 / 状态栏安全区。
  ///
  /// 沉浸式（`immersiveSticky`）下状态栏隐藏，`MediaQuery.padding` 变成 0，
  /// 但 `viewPadding` 仍保留挖孔与导航栏的真实高度，所以两者取大。
  /// 竖屏只让开上/下，横屏只让开左/右（横屏时挖孔在侧边）。
  EdgeInsets _safeInsets() {
    final MediaQueryData mq = MediaQuery.of(context);
    final EdgeInsets view = mq.viewPadding;
    final EdgeInsets pad = mq.padding;
    final double top = math.max(view.top, pad.top);
    final double bottom = math.max(view.bottom, pad.bottom);
    final double left = math.max(view.left, pad.left);
    final double right = math.max(view.right, pad.right);
    if (mq.orientation == Orientation.portrait) {
      return EdgeInsets.only(top: top, bottom: bottom);
    }
    return EdgeInsets.only(left: left, right: right);
  }

  EdgeInsets _contentPadding() {
    final EdgeInsets safe = _safeInsets();
    return EdgeInsets.fromLTRB(
      _config.marginLeft + safe.left,
      _config.marginTop + safe.top,
      _config.marginRight + safe.right,
      _config.marginBottom + safe.bottom,
    );
  }

  /// 点击区域：九宫格 3×3 各自可配动作（默认左列上一页、右列下一页、中中菜单）。
  /// 横向滑动翻页始终可用（只有「上下滚动」翻页方式才走滚动布局）。
  Widget _tapArea(double width, double height, {Widget? child}) {
    return GestureDetector(
      // v3.13：用 translucent 而不是 opaque —— opaque 会把下层 SelectionArea 的触点全挡掉，
      // 长按选字（→「书中搜索」）永远出不来。translucent 让正文也能收到长按，点按/横滑仍由这里优先处理。
      behavior: HitTestBehavior.translucent,
      // 左右滑动跟手翻页：手指拖到哪画到哪，抬手后按速度 / 距离决定翻过去或回弹。
      onHorizontalDragStart: (DragStartDetails _) {
        if (_scrollMode) return;
        _dragDx = 0;
        _turnDragging = true;
        setState(() {});
      },
      onHorizontalDragUpdate: (DragUpdateDetails details) {
        if (_scrollMode) return;
        _dragDx += details.primaryDelta ?? details.delta.dx;
        // 手指偏移量 → 翻页进度：拖过屏宽就画满一整页。
        // 往后翻 = 手指往左拖（dx 为负），往前翻 = 手指往右拖（dx 为正），各取绝对值。
        final double span = width > 0 ? width : 1.0;
        _turnProgress = (_dragDx.abs() / span).clamp(0.0, 1.0);
        setState(() {});
      },
      onHorizontalDragEnd: (DragEndDetails details) {
        final double dx = _dragDx;
        final double velocity = details.primaryVelocity ?? 0;
        _dragDx = 0;
        if (_scrollMode) return;
        final bool dragging = _turnDragging;
        _turnDragging = false;
        _turnProgress = 0.0;
        if (!dragging) return;
        setState(() {});
        // 抬手判定：甩动够快或拖过屏宽 15% 就翻过去，否则回弹到上一页。
        // 阈值与页宽都走 page_turn.dart 里的同一份常量，改一处全局生效。
        final bool turn = velocity.abs() >= flingVelocityPixelsPerSecond ||
            dx.abs() >= width * pageTurnDistanceRatio;
        if (!turn) return;
        // 往前翻（dx > 0）/ 往后翻（dx < 0）。
        if (dx > 0) {
          _prevPage();
        } else {
          _nextPage();
        }
      },
      onTapUp: (TapUpDetails details) {
        final double dx = details.localPosition.dx;
        final double dy = details.localPosition.dy;
        // 「点击区域=上下翻页」只影响点按的翻页方向，不禁止横向滑动翻页。
        if (_config.tapMode == ReaderTapMode.scroll && _scrollMode) {
          final double max = _scrollController.hasClients
              ? _scrollController.position.maxScrollExtent
              : 0;
          final double step = max * 0.3 + 100;
          if (_scrollController.hasClients) {
            final double next = (dy < height / 2
                    ? _scrollController.offset - step
                    : _scrollController.offset + step)
                .clamp(0.0, max);
            _scrollController.animateTo(next,
                duration: const Duration(milliseconds: 240), curve: Curves.easeOut);
          }
          return;
        }
        final int col = dx < width / 3 ? 0 : (dx > width * 2 / 3 ? 2 : 1);
        final int row = dy < height / 3 ? 0 : (dy > height * 2 / 3 ? 2 : 1);
        _runClickAction(_config.clickActions.cellAt(row * 3 + col));
      },
      child: child ?? const SizedBox.expand(),
    );
  }

  /// 执行九宫格里某一格配置的动作。
  void _runClickAction(ReaderClickAction action) {
    switch (action) {
      case ReaderClickAction.none:
        return;
      case ReaderClickAction.menu:
        _toggleMenu();
      case ReaderClickAction.next:
        _nextPage();
      case ReaderClickAction.prev:
        _prevPage();
      case ReaderClickAction.chapterNext:
        if (_isOnline) {
          unawaited(_goChapter(1));
        } else {
          _nextPage();
        }
      case ReaderClickAction.chapterPrev:
        if (_isOnline) {
          unawaited(_goChapter(-1));
        } else {
          _prevPage();
        }
      case ReaderClickAction.bookmark:
        unawaited(_toggleBookmark());
      case ReaderClickAction.toc:
        unawaited(_openToc());
      case ReaderClickAction.search:
        unawaited(_openSearchPanel());
      case ReaderClickAction.ttsPrev:
        unawaited(_ttsPrevParagraph());
      case ReaderClickAction.ttsNext:
        unawaited(_ttsNextParagraph());
      case ReaderClickAction.ttsToggle:
        unawaited(_ttsPauseResume());
    }
  }

  /// 朗读上一段 / 上一章（九宫格动作）。
  Future<void> _ttsPrevParagraph() async {
    await _ttsStepParagraph(-1);
  }

  /// 朗读下一段 / 下一章（九宫格动作）。
  Future<void> _ttsNextParagraph() async {
    await _ttsStepParagraph(1);
  }

  Widget _buildBody() {
    if (_loading) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            const SizedBox(height: 12),
            Text('正在打开…', style: TextStyle(fontSize: 13, color: _palette.muted)),
          ],
        ),
      );
    }
    if (_error.isNotEmpty) {
      return Center(
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 24),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              const Icon(Icons.error_outline, size: 36, color: kDanger),
              const SizedBox(height: 12),
              Text(
                _error,
                textAlign: TextAlign.center,
                style: const TextStyle(fontSize: 13, color: kDanger, height: 1.6),
              ),
              const SizedBox(height: 12),
              OutlinedButton.icon(
                onPressed: _boot,
                icon: const Icon(Icons.refresh, size: 18),
                label: const Text('重试'),
              ),
            ],
          ),
        ),
      );
    }
    if (_isOnline) return _buildOnlineReader();
    if (_isLocalTxt) return _buildTxtReader();
    if (_isLocalEpub) return _buildEpubReader();
    if (_isLocalPdf) return _buildPdfReader();
    return Center(
      child: Text('暂不支持打开这本书。',
          style: TextStyle(fontSize: 14, color: _palette.muted)),
    );
  }

  Widget _buildTxtReader() {
    if (_fullText.isEmpty) {
      return Center(
        child: Text('文件内容为空。', style: TextStyle(fontSize: 14, color: _palette.muted)),
      );
    }
    final TextStyle style = _textStyle();
    return LayoutBuilder(builder: (BuildContext context, BoxConstraints constraints) {
      final double pageW = constraints.maxWidth > 8 ? constraints.maxWidth : 300;
      final double pageH = constraints.maxHeight > 8 ? constraints.maxHeight : 400;
      if (_scrollMode) return _buildScrollingTxt(style, pageW, pageH);
      final EdgeInsets safe = _safeInsets();
      _ensureTxtPaginator(
          pageW -
              _config.marginLeft -
              _config.marginRight -
              safe.horizontal,
          pageH -
              _config.marginTop -
              _config.marginBottom -
              safe.vertical -
              _chromeHeight(),
          style);
      final TxtPaginator? paginator = _paginator;
      if (paginator == null || paginator.pageCount == 0) {
        return Center(
          child: Text('文件内容为空。', style: TextStyle(fontSize: 14, color: _palette.muted)),
        );
      }
      final int idx = _pageIndex < 0
          ? 0
          : (_pageIndex >= paginator.pageCount ? paginator.pageCount - 1 : _pageIndex);
      final Widget? txtPage = _txtPageWidget(idx, style, paginator);
      if (txtPage == null) {
        return Center(
          child: Text('文件内容为空。',
              style: TextStyle(fontSize: 14, color: _palette.muted)),
        );
      }
      return PageTurnPage(
        child: txtPage,
        turn: _config.pageTurn,
        pageId: idx,
        direction: _turnDirection,
        // 每页自带底色：翻页时新旧两页不会透出彼此的字（之前就是这样出重影）。
        background: _palette.background,
        perspective: 0.25,
        duration: Duration(milliseconds: _config.pageAnimSpeed.round()),
        // 自动阅读等回调：动画播完才继续计时下一页。
        onPageTurned: () => _pageTurnDone = true,
        // 跟手翻页：手指拖到哪画到哪（六种模式共用同一个偏移量）。
        dragProgress: _turnProgress,
        layoutWidth: pageW,
        dragging: _turnDragging,
        previewId: _turnDragging ? (idx + (_dragDx > 0 ? -1 : 1)) : null,
        previewChild: _turnDragging
            ? _txtPageWidget(idx + (_dragDx > 0 ? -1 : 1), style, paginator)
            : null,
      );
    });
  }

  /// 把 TXT 的第 [pageIndex] 页渲染成一整页（正文 + 页眉页脚）。
  ///
  /// 当前页与跟手预览时的相邻页都走这里，保证两种场合的排版一致。
  /// 页码越界（拖到书首 / 书尾之外）时返回 `null`。
  Widget? _txtPageWidget(int pageIndex, TextStyle style, TxtPaginator paginator) {
    if (pageIndex < 0 || pageIndex >= paginator.pageCount) return null;
    final String display = paginator
        .pageText(pageIndex)
        .replaceFirst(RegExp(r'[\r\n]+$'), '');
    final TtsHighlight? pageHighlight =
        _ttsHighlightFor(display, base: paginator.pageAt(pageIndex).start);
    return Padding(
      padding: _contentPadding(),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          if (_showsHeader)
            _chromeBar(_config.header, _headerBarHeight),
          Expanded(
            child: Align(
              alignment: Alignment.topLeft,
              child: SelectionArea(
                focusNode: _focusFor(pageIndex),
                onSelectionChanged: _onTextChanged,
                contextMenuBuilder: _selectionMenuBuilder,
                child: ReaderText(
                  text: display,
                  style: style,
                  config: _config,
                  paraSpacing: _config.paragraphSpacing,
                  highlight: pageHighlight,
                  onTapParagraph: (int offset) =>
                      _ttsTapParagraph(localOffset: offset + paginator.pageAt(pageIndex).start),
                ),
              ),
            ),
          ),
          if (_showsFooter)
            _chromeBar(_config.footer, _footerHeight)
          else
            _pageFooter(pageIndex, paginator.pageCount),
        ],
      ),
    );
  }

  /// 把当前朗读段落换算成**相对 [display] 文本**的高亮区间（TXT / 在线自绘用）。
  ///
  /// [display] 是即将渲染的那段文本（TXT 是当前页文本，在线是当前章正文），
  /// [base] 是它在整本 / 整章正文里的起始偏移。返回 `null` 表示当前没有高亮。
  TtsHighlight? _ttsHighlightFor(String display, {int base = 0}) {
    final TtsParagraph? paragraph = TtsService.instance.highlightedParagraph;
    if (paragraph == null || paragraph.text.isEmpty) return null;
    // 段落在朗读范围正文里的绝对区间 → 换算到 [display] 的局部区间。
    // 段落可能比一页还长（跨页）：两端夹到页内，只高亮落在本页的那部分。
    final int start = paragraph.startOffset - base;
    final int end = paragraph.endOffset - base;
    final int s = start < 0 ? 0 : start;
    final int e = end > display.length ? display.length : end;
    if (e <= s) return null;
    return TtsHighlight(start: s, end: e);
  }

  /// 页脚小字（多看阅读样式）：左下角时间，右下角页码 + 百分比。
  Widget _pageFooter(int page, int total) {
    final TextStyle footerStyle =
        TextStyle(fontSize: 11, height: 1.2, color: _palette.muted);
    final double percent = total > 0 ? (page + 1) / total : 0;
    return SizedBox(
      height: _footerHeight,
      child: Align(
        alignment: Alignment.bottomCenter,
        child: Row(
          children: <Widget>[
            Text(_formatClock(), style: footerStyle),
            const Spacer(),
            Text(
              '${page + 1}/$total  ${(percent * 100).toStringAsFixed(1)}%',
              style: footerStyle,
            ),
          ],
        ),
      ),
    );
  }

  Widget _buildScrollingTxt(TextStyle style, double width, double height) {
    return Padding(
      padding: _contentPadding(),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          if (_showsHeader) _chromeBar(_config.header, _headerBarHeight),
          Expanded(
            child: SelectionArea(
              focusNode: _selectionFocusNode,
              onSelectionChanged: _onTextChanged,
              contextMenuBuilder: _selectionMenuBuilder,
              child: SingleChildScrollView(
                controller: _scrollController,
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    ReaderText(
                      text: _fullText,
                      style: style,
                      config: _config,
                      paraSpacing: _config.paragraphSpacing,
                      highlight: _ttsHighlightFor(_fullText),
                      scrollController: _scrollController,
                    ),
                  ],
                ),
              ),
            ),
          ),
          if (_showsFooter) _chromeBar(_config.footer, _footerHeight),
        ],
      ),
    );
  }

  Widget _buildOnlineReader() {
    final TextStyle style = _textStyle();
    final bool loading = _chapterLoading;
    // 网络未回来：正文区直接换成「下一章加载中」占位页（不再整屏遮罩挡住正在读的内容）。
    final String content = loading
        ? _chapterContent
        : (_chapterContent.isEmpty ? '（本章暂无正文）' : _chapterContent);
    // 「上下滚动」保持章级连续滚动；其余翻页方式复用 TXT 的分页，横向翻页动画生效。
    if (!_scrollMode && !loading && _chapterContent.isNotEmpty) {
      return _buildPagedOnlineReader(style, content);
    }
    return Padding(
      padding: _contentPadding(),
      child: Stack(
        children: <Widget>[
          Positioned.fill(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: <Widget>[
                if (_showsHeader) _chromeBar(_config.header, _headerBarHeight),
                Expanded(
                  child: loading
                      ? _loadingPlaceholder()
                      : SingleChildScrollView(
                          controller: _scrollController,
                          child: SelectionArea(
                            focusNode: _selectionFocusNode,
                            onSelectionChanged: _onTextChanged,
                            contextMenuBuilder: _selectionMenuBuilder,
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: <Widget>[
                                if (_chapterTitle.isNotEmpty) ...<Widget>[
                                  SizedBox(
                                    width: double.infinity,
                                    child: Text(
                                      _chapterTitle,
                                      textAlign: TextAlign.center,
                                      style: TextStyle(
                                        fontSize: _config.fontSize + 5,
                                        fontWeight: FontWeight.w700,
                                        color: _foreground,
                                        height: 1.4,
                                        fontFamily: readerFontById(_config.fontId)
                                                    .family
                                                    .isEmpty
                                                ? null
                                                : readerFontById(_config.fontId).family,
                                      ),
                                    ),
                                  ),
                                  const SizedBox(height: 14),
                                ],
                                ReaderText(
                                  text: content,
                                  style: style,
                                  config: _config,
                                  paraSpacing: _config.paragraphSpacing,
                                  highlight: _ttsHighlightFor(content),
                                  scrollController: _scrollController,
                                  onTapParagraph: (int offset) =>
                                      _ttsTapParagraph(localOffset: offset),
                                ),
                                const SizedBox(height: 120),
                              ],
                            ),
                          ),
                        ),
                ),
                if (_showsFooter) _chromeBar(_config.footer, _footerHeight),
              ],
            ),
          ),
        ],
      ),
    );
  }

  /// 在线书的分页阅读：章节正文复用 [TxtPaginator] 分页，页面套 [PageTurnPage]，
  /// 横向翻页动画对在线书生效（「上下滚动」模式不走这里，保持章级连续滚动）。
  Widget _buildPagedOnlineReader(TextStyle style, String content) {
    return LayoutBuilder(builder: (BuildContext context, BoxConstraints constraints) {
      final double pageW = constraints.maxWidth > 8 ? constraints.maxWidth : 300;
      final double pageH = constraints.maxHeight > 8 ? constraints.maxHeight : 400;
      final EdgeInsets safe = _safeInsets();
      // 章节标题占一行：分页高度要扣掉，否则正文会被标题挤出去（溢出）。
      final double bodyHeight = pageH -
          _config.marginTop -
          _config.marginBottom -
          safe.vertical -
          _chromeHeight() -
          (_chapterTitle.isNotEmpty ? _onlineTitleHeight(style) : 0);
      _ensureOnlinePaginator(
          pageW - _config.marginLeft - _config.marginRight - safe.horizontal,
          bodyHeight,
          style,
          content);
      final TxtPaginator? paginator = _onlinePaginator;
      if (paginator == null || paginator.pageCount == 0) {
        return Center(
          child: Text('本章内容为空。',
              style: TextStyle(fontSize: 14, color: _palette.muted)),
        );
      }
      final int idx = _onlinePageIndex < 0
          ? 0
          : (_onlinePageIndex >= paginator.pageCount
              ? paginator.pageCount - 1
              : _onlinePageIndex);
      final Widget? onlinePage = _onlinePageWidget(idx, style, paginator);
      if (onlinePage == null) {
        return Center(
          child: Text('本章内容为空。',
              style: TextStyle(fontSize: 14, color: _palette.muted)),
        );
      }
      return PageTurnPage(
        child: onlinePage,
        turn: _config.pageTurn,
        pageId: idx,
        direction: _turnDirection,
        background: _palette.background,
        perspective: 0.25,
        duration: Duration(milliseconds: _config.pageAnimSpeed.round()),
        onPageTurned: () => _pageTurnDone = true,
        dragProgress: _turnProgress,
        layoutWidth: pageW,
        dragging: _turnDragging,
        previewId: _turnDragging ? (idx + (_dragDx > 0 ? -1 : 1)) : null,
        previewChild: _turnDragging
            ? _onlinePageWidget(idx + (_dragDx > 0 ? -1 : 1), style, paginator)
            : null,
      );
    });
  }

  /// 按当前视口尺寸把在线书的当前章正文切成页（章号 / 正文长度 / 尺寸 / 字号变了就重排）。
  void _ensureOnlinePaginator(double width, double height, TextStyle style, String text) {
    final String key = '${_chapterIndex}|${text.length}|${width.toStringAsFixed(1)}|'
        '${height.toStringAsFixed(1)}|${style.fontSize}|${style.height}';
    if (key == _onlinePaginatorKey && _onlinePaginator != null) return;
    // 规则变更后重排：按「章节 + 百分比」换算出的字符偏移恢复位置。
    final int anchor = _pendingOnlineAnchor ??
        (_onlinePaginator == null ? 0 : _onlinePaginator!.pageAt(_onlinePageIndex).start);
    _pendingOnlineAnchor = null;
    _onlinePaginator = TxtPaginator.paginate(
      text: text,
      width: width,
      height: height,
      style: style,
    );
    _onlinePaginatorKey = key;
    final int count = _onlinePaginator!.pageCount;
    _onlinePageIndex = count == 0 ? 0 : _onlinePaginator!.getPageForOffset(anchor);
    if (_onlinePageIndex >= count && count > 0) {
      _onlinePageIndex = count - 1;
    }
  }

  /// 在线书分页模式下章节标题占的高度（标题字号 + 行高 + 下方间距）。
  double _onlineTitleHeight(TextStyle style) =>
      (style.fontSize ?? _config.fontSize + 5) * 1.4 + 14;

  /// 把在线书的第 [pageIndex] 页渲染成一整页（章节标题 + 正文 + 页脚）。
  Widget? _onlinePageWidget(int pageIndex, TextStyle style, TxtPaginator paginator) {
    if (pageIndex < 0 || pageIndex >= paginator.pageCount) return null;
    final String display = paginator
        .pageText(pageIndex)
        .replaceFirst(RegExp(r'[\r\n]+$'), '');
    final TtsHighlight? pageHighlight =
        _ttsHighlightFor(display, base: paginator.pageAt(pageIndex).start);
    return Padding(
      padding: _contentPadding(),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          if (_showsHeader) _chromeBar(_config.header, _headerBarHeight),
          Expanded(
            child: SelectionArea(
              focusNode: _selectionFocusNode,
              onSelectionChanged: _onTextChanged,
              contextMenuBuilder: _selectionMenuBuilder,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  if (_chapterTitle.isNotEmpty) ...<Widget>[
                    SizedBox(
                      width: double.infinity,
                      child: Text(
                        _chapterTitle,
                        textAlign: TextAlign.center,
                        style: TextStyle(
                          fontSize: _config.fontSize + 5,
                          fontWeight: FontWeight.w700,
                          color: _foreground,
                          height: 1.4,
                          fontFamily: readerFontById(_config.fontId).family.isEmpty
                              ? null
                              : readerFontById(_config.fontId).family,
                        ),
                      ),
                    ),
                    const SizedBox(height: 14),
                  ],
                  Align(
                    alignment: Alignment.topLeft,
                    child: ReaderText(
                      text: display,
                      style: style,
                      config: _config,
                      paraSpacing: _config.paragraphSpacing,
                      highlight: pageHighlight,
                      onTapParagraph: (int offset) =>
                          _ttsTapParagraph(localOffset: offset + paginator.pageAt(pageIndex).start),
                    ),
                  ),
                ],
              ),
            ),
          ),
          if (_showsFooter)
            _chromeBar(_config.footer, _footerHeight)
          else
            _onlinePageFooter(pageIndex, paginator.pageCount),
        ],
      ),
    );
  }

  /// 在线书分页模式的页脚：左下角时间，右下角「第 x / y 页 · 章号」。
  Widget _onlinePageFooter(int page, int total) {
    final TextStyle footerStyle =
        TextStyle(fontSize: 11, height: 1.2, color: _palette.muted);
    final double percent = total > 0 ? (page + 1) / total : 0;
    return SizedBox(
      height: _footerHeight,
      child: Align(
        alignment: Alignment.bottomCenter,
        child: Row(
          children: <Widget>[
            Text(_formatClock(), style: footerStyle),
            const Spacer(),
            Text('${page + 1}/$total  ${(percent * 100).toStringAsFixed(1)}%',
                style: footerStyle),
          ],
        ),
      ),
    );
  }

  /// 翻章时「下一章加载中」的占位页：正文区不空白、也不用整屏遮罩。
  Widget _loadingPlaceholder() {
    final bool prefetching = _nextChapterPrefetching;
    return Column(
      children: <Widget>[
        const SizedBox(height: 96),
        Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const SizedBox(
              width: 22,
              height: 22,
              child: CircularProgressIndicator(
                strokeWidth: 2,
                color: kPrimary,
              ),
            ),
            const SizedBox(width: 10),
            Text(
              prefetching ? '下一章加载中…' : '正在加载章节…',
              style: TextStyle(fontSize: 13, color: kMuted),
            ),
          ],
        ),
        if (_chapterContent.isNotEmpty) ...<Widget>[
          const SizedBox(height: 28),
          ReaderText(
            text: _chapterContent,
            style: _textStyle(),
            config: _config,
            paraSpacing: _config.paragraphSpacing,
          ),
        ],
      ],
    );
  }

  Widget _buildEpubReader() {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    // 排版变更不再重建整个 WebView：通过 setTypography 即时生效。
    _applyEpubTypography();
    unawaited(_applyEpubReplaceRules());
    return Padding(
      padding: _safeInsets(),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          if (_showsHeader) _chromeBar(_config.header, _headerBarHeight),
          Expanded(
            child: _webTransitionLayer(
              EpubReaderView(
                key: _epubKey,
                fileBytes: bytes,
                initialCfi: _epubInitialCfi,
                onProgress: _onEpubProgress,
                backgroundColorHex: _palette.hexBackground,
                foregroundColorHex: _foregroundHex,
                fontSize: _config.fontSize,
                lineHeight: _config.lineHeight,
                // 首屏就带上当前规则；规则变更走 setReplaceRules 下发，不重建 WebView。
                replaceRulesJson: _builtinReplaceRulesJson(),
                bookKey: _replaceBookKey,
              ),
            ),
          ),
          if (_showsFooter) _chromeBar(_config.footer, _footerHeight),
        ],
      ),
    );
  }

  Widget _buildPdfReader() {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    // PDF 只对 currentText()（听书 / 书内搜索）替换，画面不替换（方案 Q5）。
    unawaited(_applyPdfReplaceRules());
    return Padding(
      padding: _safeInsets(),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          if (_showsHeader) _chromeBar(_config.header, _headerBarHeight),
          Expanded(
            child: _webTransitionLayer(
              PdfReaderView(
                key: _pdfKey,
                fileBytes: bytes,
                initialPage: _pdfInitialPage,
                onProgress: _onPdfProgress,
                backgroundColorHex: _palette.hexBackground,
                foregroundColorHex: _foregroundHex,
              ),
            ),
          ),
          if (_showsFooter) _chromeBar(_config.footer, _footerHeight),
        ],
      ),
    );
  }

  /// 把当前文字替换规则下发给 PDF 视图（只作用于 currentText 取到的文字）。
  Future<void> _applyPdfReplaceRules() async {
    final PdfReaderViewState? state = _pdfKey.currentState;
    if (state == null) return;
    await state.setReplaceRules(_builtinReplaceRulesJson(), bookKey: _replaceBookKey);
  }

  /// 把当前排版配置（字号 / 行距 / 段距 / 对齐 / 首行缩进 / 字重 / 页边距 / 字体族）
  /// 通过 `setTypography` 推到 EPUB 的 WebView 里（不重建页面）。
  /// 上一次推给 WebView 的排版（签名），没变就不再重复灌 JS。
  String _lastEpubTypography = '';

  void _applyEpubTypography() {
    final EpubReaderViewState? state = _epubKey.currentState;
    if (state == null) return;
    final EpubTypography typography = EpubTypography(
      fontSize: _config.fontSize,
      lineHeight: _config.lineHeight,
      paragraphSpacing: _config.paragraphSpacing,
      fontWeight: _config.fontWeight,
      alignment: _config.alignment,
      firstLineIndent: _config.firstLineIndent,
      fontFamily: readerFontById(_config.fontId).family,
      paddingLeft: _config.marginLeft,
      paddingRight: _config.marginRight,
      paddingTop: _config.marginTop,
      paddingBottom: _config.marginBottom,
    );
    final String signature = jsonEncode(typography.toJson());
    if (signature == _lastEpubTypography) return;
    _lastEpubTypography = signature;
    unawaited(state.setTypography(typography));
  }

  /// 把当前文字替换规则下发给 EPUB 的 WebView（规则没变时由页面自己跳过）。
  Future<void> _applyEpubReplaceRules() async {
    final EpubReaderViewState? state = _epubKey.currentState;
    if (state == null) return;
    await state.setReplaceRules(_builtinReplaceRulesJson(), bookKey: _replaceBookKey);
  }

  /// EPUB / PDF 翻页（按钮与滑动都走这里）。动画按设置里的「翻页方式」播：
  /// 无动画 = 立刻翻；淡入淡出 = 淡出 → 翻页 → 淡入；覆盖 = 新页从一侧盖上来；
  /// 滑动 = 旧页滑走、新页从另一侧滑入；仿真 = 3D 翻页（旧页折过去、新页展开）。
  Future<void> _webNextPage() => _webTurn(1);

  Future<void> _webPrevPage() => _webTurn(-1);

  Future<void> _webTurn(int delta) async {
    final ReaderPageTurn mode = _config.pageTurn;
    final AnimationController? controller = _webTurnController;
    if (mode == ReaderPageTurn.none ||
        mode == ReaderPageTurn.scroll ||
        controller == null ||
        (_isLocalPdf && _pdfReflow)) {
      // 无动画（或动画控制器没建好、PDF 重排时是滚动翻页）：直接翻。
      _doWebTurn(delta);
      return;
    }
    if (controller.isAnimating) return;
    _webTurnDelta = delta;
    _webTurnMode = mode;
    _webTurnSwapped = false;
    _pageTurnDone = false;
    setState(() => _webTransitioning = true);
    try {
      await controller.forward(from: 0).orCancel;
    } catch (_) {
      // 动画被打断（例如页面被关掉）：没翻过的话补翻一次。
      if (!_webTurnSwapped) _doWebTurn(delta);
    }
    if (mounted) {
      setState(() => _webTransitioning = false);
    }
  }

  /// 真正让网页翻页（在动画中点调用，此时旧页已经转走 / 滑走）。
  void _doWebTurn(int delta) {
    if (_isLocalEpub) {
      final EpubReaderViewState? state = _epubKey.currentState;
      if (state != null) unawaited(state.turnPage(delta));
    } else {
      final PdfReaderViewState? state = _pdfKey.currentState;
      if (state != null) unawaited(state.turnPage(delta));
    }
  }

  void _onWebTurnTick() {
    final AnimationController? controller = _webTurnController;
    if (controller == null) return;
    if (!_webTurnSwapped && controller.value >= 0.5) {
      _webTurnSwapped = true;
      _doWebTurn(_webTurnDelta);
    }
    if (mounted) setState(() {});
  }

  /// PDF「重排」是否打开（v3.7）：把每页文字重新排成可上下滚动的正文。
  bool _pdfReflow = false;

  void _togglePdfReflow() {
    if (!_isLocalPdf) return;
    setState(() => _pdfReflow = !_pdfReflow);
    final PdfReaderViewState? state = _pdfKey.currentState;
    if (state != null) unawaited(state.setReflow(_pdfReflow));
  }

  bool _webTransitioning = false;
  AnimationController? _webTurnController;
  int _webTurnDelta = 1;
  bool _webTurnSwapped = false;
  ReaderPageTurn _webTurnMode = ReaderPageTurn.cover;

  /// EPUB / PDF 的过渡时长：读设置里的「动画时长」，设置缺失时保留 200ms 兜底。
  Duration get _webTransitionDuration {
    final double speed = _config.pageAnimSpeed;
    final int milliseconds = (speed.isFinite && speed > 0) ? speed.round() : 200;
    return Duration(milliseconds: milliseconds);
  }

  /// EPUB / PDF 的过渡层：按「翻页方式」给 WebView 套不同的动画。
  ///
  /// 动画分上下两半：上半程旧页离开，中点（t = 0.5）真正翻页，下半程新页进场。
  Widget _webTransitionLayer(Widget child) {
    final AnimationController? controller = _webTurnController;
    if (controller == null || !_webTransitioning) return child;
    return AnimatedBuilder(
      animation: controller,
      child: child,
      builder: (BuildContext context, Widget? animatedChild) {
        final Widget page = animatedChild ?? const SizedBox.shrink();
        final double t = controller.value;
        // 每半程的进度 0..1。
        final double phase = t < 0.5 ? t * 2 : (t - 0.5) * 2;
        // 往后翻：新页从右侧来；往前翻：新页从左侧来。
        final double dir = _webTurnDelta >= 0 ? 1 : -1;
        switch (_webTurnMode) {
          case ReaderPageTurn.fade:
            // 淡出 → 翻页 → 淡入。
            final double opacity = t < 0.5 ? 1 - phase : phase;
            return Opacity(opacity: opacity.clamp(0.0, 1.0), child: page);
          case ReaderPageTurn.cover:
            // 覆盖：上半程旧页不动，下半程新页从一侧盖上来（带一条投影）。
            final double dx = t < 0.5
                ? 0.0
                : (1 - Curves.easeOutCubic.transform(phase)) * dir;
            return ClipRect(child: _slidePage(page, dx, shadowSide: t >= 0.5 ? -dir.toInt() : 0));
          case ReaderPageTurn.swipe:
            // 滑动：上半程旧页滑走，下半程新页从另一侧滑入。
            final double dx = t < 0.5
                ? -Curves.easeInCubic.transform(phase) * dir
                : (1 - Curves.easeOutCubic.transform(phase)) * dir;
            return ClipRect(child: _slidePage(page, dx));
          case ReaderPageTurn.simulation:
          case ReaderPageTurn.scroll:
            // 仿真：3D 翻页，绕书脊折过去再展开。
            final double angle = (math.pi / 2) * (t < 0.5 ? phase : 1 - phase);
            return _flipPage(page, angle: angle, forward: dir > 0);
          case ReaderPageTurn.none:
            return page;
        }
      },
    );
  }

  /// 平移一页（[dx] 为屏幕宽度的倍数）；[shadowSide] 为 -1 时在左边缘加投影、1 时在右边缘。
  Widget _slidePage(Widget page, double dx, {int shadowSide = 0}) {
    final Widget moved = FractionalTranslation(
      translation: Offset(dx, 0),
      child: page,
    );
    if (shadowSide == 0) return moved;
    return Stack(
      fit: StackFit.expand,
      children: <Widget>[
        moved,
        Positioned(
          left: shadowSide < 0 ? 0 : null,
          right: shadowSide > 0 ? 0 : null,
          top: 0,
          bottom: 0,
          width: 28,
          child: IgnorePointer(
            child: DecoratedBox(
              decoration: BoxDecoration(
                gradient: LinearGradient(
                  begin: shadowSide < 0 ? Alignment.centerLeft : Alignment.centerRight,
                  end: shadowSide < 0 ? Alignment.centerRight : Alignment.centerLeft,
                  colors: <Color>[Colors.black.withOpacity(0.28), Colors.transparent],
                ),
              ),
            ),
          ),
        ),
      ],
    );
  }

  /// 3D 翻页：绕书脊（往后翻是左边缘、往前翻是右边缘）折过去再展开，越接近侧立越暗。
  Widget _flipPage(Widget page, {required double angle, required bool forward}) {
    return LayoutBuilder(
      builder: (BuildContext context, BoxConstraints constraints) {
        final double width = constraints.maxWidth.isFinite ? constraints.maxWidth : 1;
        final double originX = forward ? 0 : width;
        final double signed = forward ? -angle : angle;
        final Matrix4 matrix = Matrix4.identity()
          ..setEntry(3, 2, 0.0015)
          ..translate(originX, 0.0)
          ..rotateY(signed)
          ..translate(-originX, 0.0);
        final double shade = 0.3 * (angle / (math.pi / 2)).clamp(0.0, 1.0);
        return ClipRect(
          child: Transform(
            alignment: Alignment.topLeft,
            transform: matrix,
            child: DecoratedBox(
              position: DecorationPosition.foreground,
              decoration: BoxDecoration(color: Colors.black.withOpacity(shade)),
              child: page,
            ),
          ),
        );
      },
    );
  }

  // ---------------------------------------------------------------- 菜单

  Widget _buildTopBar() {
    final Color ink = _foreground;
    return Container(
      // 底色写进 decoration 里（同时给 `color` 和 `decoration` 会断言失败）。
      padding: EdgeInsets.fromLTRB(
        4,
        math.max(MediaQuery.of(context).viewPadding.top,
                MediaQuery.of(context).padding.top) +
            6,
        8,
        6,
      ),
      decoration: BoxDecoration(
        color: _palette.panel,
        border: Border(bottom: BorderSide(color: _palette.border)),
      ),
      child: SafeArea(
        top: false,
        child: Row(
          children: <Widget>[
            IconButton(
              tooltip: '返回',
              onPressed: () => Navigator.of(context).maybePop(),
              icon: Icon(Icons.arrow_back, size: 22, color: ink),
            ),
            Expanded(
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: <Widget>[
                  Text(
                    _headerTitle,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: 14.5, fontWeight: FontWeight.w700, color: ink),
                  ),
                  Text(
                    _currentChapterLabel,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: 11, color: _palette.muted),
                  ),
                ],
              ),
            ),
            if (_isOnline && _bookId == null)
              IconButton(
                tooltip: _adding ? '正在加入' : '加入书架',
                onPressed: _adding ? null : _addToShelf,
                icon: Icon(Icons.bookmark_add_outlined, size: 21, color: ink),
              ),
            IconButton(
              tooltip: '更多',
              onPressed: _showMoreMenu,
              icon: Icon(Icons.more_vert, size: 21, color: ink),
            ),
          ],
        ),
      ),
    );
  }

  Future<void> _showMoreMenu() async {
    final List<PopupMenuEntry<String>> items = <PopupMenuEntry<String>>[
      const PopupMenuItem<String>(value: 'font', child: Text('字号')),
      const PopupMenuItem<String>(value: 'bookmark', child: Text('书签')),
      const PopupMenuItem<String>(value: 'settings', child: Text('阅读设置')),
    ];
    if (_isOnline) {
      items.add(const PopupMenuItem<String>(
        value: 'shelf',
        child: Text('加入书架'),
      ));
      items.add(const PopupMenuItem<String>(
        value: 'switch_source',
        child: Text('换源'),
      ));
    }
    final String? picked = await showMenu<String>(
      context: context,
      position: const RelativeRect.fromLTRB(200, 60, 0, 0),
      items: items,
    );
    if (picked == null || !mounted) return;
    switch (picked) {
      case 'font':
        await _openSettings();
      case 'bookmark':
        await _toggleBookmark();
      case 'settings':
        await _openSettings();
      case 'shelf':
        await _addToShelf();
      case 'switch_source':
        await _openSourceSwitch();
    }
  }

  Widget _buildBottomBar() {
    final Color ink = _foreground;
    final List<_ToolButton> tools = <_ToolButton>[
      _ToolButton(Icons.list_alt, '目录', _openToc),
      _ToolButton(Icons.track_changes, '进度', _openProgress),
      if (_isLocalPdf)
        _ToolButton(
          _pdfReflow ? Icons.article : Icons.reorder,
          '重排',
          _togglePdfReflow,
        ),
      if (_ttsEnabled)
        _ToolButton(Icons.headphones, '听书', () => _openTtsPanel()),
      _ToolButton(
        Icons.nights_stay,
        '夜间',
        () {
          final bool dark = _palette.isDark;
          unawaited(_applyConfig(_config
            ..followSystem = false
            ..paletteId = dark ? 'warm' : 'dark'
            ..customBg = ''));
        },
      ),
      _ToolButton(Icons.settings, '设置', _openSettings),
      _ToolButton(Icons.search, '搜索', _openSearchPanel),
      _ToolButton(Icons.text_fields, '替换', _openReplaceRules),
    ];
    return Container(
      decoration: BoxDecoration(
        color: _palette.panel,
        border: Border(top: BorderSide(color: _palette.border)),
      ),
      child: Padding(
        padding: EdgeInsets.only(
          bottom: math.max(MediaQuery.of(context).viewPadding.bottom,
              MediaQuery.of(context).padding.bottom),
        ),
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 6),
          child: Row(
            children: <Widget>[
              for (final _ToolButton tool in tools)
                Expanded(
                  child: GestureDetector(
                    onTap: tool.action,
                    behavior: HitTestBehavior.opaque,
                    child: Column(
                      mainAxisSize: MainAxisSize.min,
                      children: <Widget>[
                        Icon(tool.icon, size: 21, color: ink),
                        const SizedBox(height: 3),
                        Text(tool.label,
                            style: TextStyle(fontSize: 10.5, color: _palette.muted)),
                      ],
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
    );
  }

  /// 打开听书播放面板（底部面板，替换原弹出菜单）。
  Future<void> _openTtsPanel() async {
    await showModalBottomSheet<void>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _TtsPanel(
        palette: _palette,
        onPickVoice: () => _openVoiceSheet(),
        onPickEngine: () => _openEngineSheet(),
        onPickSleep: (int minutes) => _applySleep(minutes),
        onStep: (int delta) => _ttsStepParagraph(delta),
        onChapter: (int delta) => _ttsGoChapter(delta),
        onPlayPause: _ttsPauseResume,
        onStop: _ttsStop,
        onRate: (double value) => _applyTtsRate(value),
      ),
    );
    if (mounted) setState(() {});
  }

  /// 应用定时关闭（面板第三行选择后回调）。
  void _applySleep(int minutes) {
    final TtsService tts = TtsService.instance;
    _sleepMinutes = minutes;
    if (minutes == 0) {
      tts.cancelSleepTimer();
      if (mounted) _showSnack('已关闭定时停止');
    } else {
      tts.startSleepTimer(Duration(minutes: minutes));
      if (mounted) _showSnack('$minutes 分钟后自动停止朗读');
    }
    if (mounted) setState(() {});
  }

  /// 音色选择：列出本机中文音色，选中后持久化 `tts_voice` / `tts_voice_locale`。
  Future<void> _openVoiceSheet() async {
    final TtsService tts = TtsService.instance;
    final List<TtsVoiceInfo> voices = await tts.availableVoices(chineseOnly: true);
    if (!mounted) return;
    if (voices.isEmpty) {
      _showSnack('本机没有可用的中文音色（请在系统设置里安装中文语音包）');
      return;
    }
    final String hint = voices.length == 1
        ? '本机只提供 1 种中文音色'
        : '共 ${voices.length} 种中文音色';
    final TtsVoiceInfo? pickedVoice = await showModalBottomSheet<TtsVoiceInfo>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _TtsListSheet(
        palette: _palette,
        title: '选择音色',
        hint: hint,
        labels: <String>[for (final TtsVoiceInfo v in voices) v.display],
        subLabels: <String>[for (final TtsVoiceInfo v in voices) v.locale],
        selected: <int>[
          for (int i = 0; i < voices.length; i++)
            if (voices[i].name == _ttsVoice) i
        ],
        onPick: (int index) => Navigator.of(ctx).pop(voices[index]),
      ),
    );
    if (pickedVoice == null || !mounted) return;
    final bool ok = await tts.setVoiceById(pickedVoice.name, pickedVoice.locale);
    if (!ok) {
      _showSnack('切换音色失败，已保留原音色');
      return;
    }
    _ttsVoice = pickedVoice.name;
    _ttsVoiceLocale = pickedVoice.locale;
    _queueSettings(<String, dynamic>{
      'tts_voice': pickedVoice.name,
      'tts_voice_locale': pickedVoice.locale,
    });
    _showSnack('已切换音色：${pickedVoice.display}');
    if (mounted) setState(() {});
  }

  /// 朗读引擎选择：列表里第一项是「系统默认」。
  Future<void> _openEngineSheet() async {
    final TtsService tts = TtsService.instance;
    final List<TtsEngineInfo> engines = await tts.availableEngines();
    if (!mounted) return;
    if (engines.length <= 1) {
      _showSnack('本机只有一个朗读引擎（系统默认）');
      return;
    }
    final TtsEngineInfo? pickedEngine = await showModalBottomSheet<TtsEngineInfo>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _TtsListSheet(
        palette: _palette,
        title: '选择朗读引擎',
        hint: '切换引擎后需要重新点「播放当前章」才生效',
        labels: <String>[
          for (final TtsEngineInfo e in engines)
            e.packageName.isEmpty ? '系统默认' : e.display
        ],
        subLabels: <String>[
          for (final TtsEngineInfo e in engines)
            e.packageName.isEmpty ? '' : '包名：${e.packageName}'
        ],
        selected: <int>[
          for (int i = 0; i < engines.length; i++)
            if (engines[i].id == _ttsEngine) i
        ],
        onPick: (int index) => Navigator.of(ctx).pop(engines[index]),
      ),
    );
    if (pickedEngine == null || !mounted) return;
    final bool ok = await tts.setEngine(pickedEngine.id);
    if (!ok) {
      _showSnack('切换引擎失败，已保留原引擎');
      return;
    }
    _ttsEngine = pickedEngine.id;
    _queueSettings(<String, dynamic>{'tts_engine': pickedEngine.id});
    _showSnack(pickedEngine.id.isEmpty
        ? '已切回系统默认朗读引擎'
        : '已切换朗读引擎：${pickedEngine.display}');
    if (mounted) setState(() {});
  }

  // ---------------------------------------------------------------- 文字替换入口

  /// 打开文字替换管理页（带当前书的 bookKey，新增规则默认「仅本书生效」）。
  ///
  /// 返回后规则有变化就清掉用旧规则算出来的正文 / 目录 / 分页缓存，按「章节 + 百分比」恢复位置。
  Future<void> _openReplaceRules() async {
    _hideMenu();
    final String before = _replaceRules.encodeJson();
    await Navigator.of(context).push(MaterialPageRoute<void>(
      builder: (BuildContext ctx) => ReplaceRulesScreen(initialScope: _replaceBookKey),
    ));
    if (!mounted || _disposed) return;
    await _loadReplaceRules();
    if (!mounted || _disposed) return;
    if (_replaceRules.encodeJson() == before) return;
    await _applyReplaceRulesChange();
  }

  /// 规则变了：清章节缓存 / 分页缓存，按「章节 + 百分比」恢复位置（书签 / 进度可能轻微偏移）。
  Future<void> _applyReplaceRulesChange() async {
    if (_isOnline) {
      final double pct = _chapterPercent.clamp(0.0, 1.0).toDouble();
      _chapterCache.clear();
      _chapterTitles.clear();
      _tocLoaded = false;
      _tocLoading = false;
      _onlinePaginator = null;
      _onlinePaginatorKey = '';
      _onlinePageIndex = 0;
      final _ChapterData? data = await _fetchChapter(_chapterIndex);
      if (!mounted || _disposed) return;
      if (data != null) {
        _applyChapter(data, scrollPercent: pct);
        // 分页模式按章内百分比换算成字符偏移，重建分页器时定位到附近那一页。
        if (!_scrollMode) _pendingOnlineAnchor = (pct * data.content.length).round();
      }
      unawaited(_loadToc());
      unawaited(_preloadNextChapter());
      _scheduleProgress(_onlineProgressParams());
      return;
    }
    if (_isLocalTxt) {
      // 记下当前位置：章节序号 + 章内百分比。
      final int offset = _paginator?.pageAt(_pageIndex).start ?? _txtOffset;
      final int chapterIdx = _currentTxtChapterIndex();
      final TxtChapter? chapter = _txtChapters.isEmpty ? null : _txtChapters[chapterIdx];
      double within = 0;
      if (chapter != null) {
        final int chapterStart = chapter.start;
        final int chapterEnd = chapterIdx + 1 < _txtChapters.length
            ? _txtChapters[chapterIdx + 1].start
            : _fullText.length;
        if (chapterEnd > chapterStart) {
          within = ((offset - chapterStart) / (chapterEnd - chapterStart))
              .clamp(0.0, 1.0)
              .toDouble();
        }
      }
      // 用原文重算，不重读文件。
      final String replaced = await _applyRules(_rawFullText);
      if (!mounted || _disposed) return;
      _fullText = replaced;
      _txtChapters = await _splitTxtChaptersWithRules(replaced);
      if (!mounted || _disposed) return;
      int anchor = 0;
      if (chapter != null && _txtChapters.isNotEmpty) {
        final int idx = chapterIdx < _txtChapters.length ? chapterIdx : _txtChapters.length - 1;
        final TxtChapter c = _txtChapters[idx];
        final int chapterStart = c.start;
        final int chapterEnd =
            idx + 1 < _txtChapters.length ? _txtChapters[idx + 1].start : replaced.length;
        anchor = (chapterStart + (within * (chapterEnd - chapterStart)).round())
            .clamp(0, replaced.length)
            .toInt();
      }
      _paginator = null;
      _paginatorKey = '';
      _pageIndex = 0;
      _pendingAnchor = anchor;
      _txtOffset = anchor;
      if (mounted) setState(() {});
      _scheduleProgress(_currentProgressParams());
      return;
    }
    if (_isLocalEpub) {
      // 目录标题也替换过：清掉缓存，下次打开目录按新规则重建。
      _epubToc = <TocEntry>[];
      await _applyEpubReplaceRules();
      if (mounted) setState(() {});
      return;
    }
    if (_isLocalPdf) {
      await _applyPdfReplaceRules();
      return;
    }
  }

  // ---------------------------------------------------------------- 书内搜索

  /// 打开搜索面板：TXT 搜整本、在线书搜当前章、EPUB / PDF 搜当前节 / 页。
  Future<void> _openSearchPanel() async {
    final String scope = _searchScopeLabel();
    final List<BookSearchHit>? result = await showModalBottomSheet<List<BookSearchHit>>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _BookSearchSheet(
        palette: _palette,
        scope: scope,
        onSearch: (String keyword) async {
          final List<BookSearchHit> hits = await _runBookSearch(keyword);
          if (ctx.mounted) Navigator.of(ctx).pop(hits);
          return null;
        },
      ),
    );
    if (result == null || !mounted) return;
    if (result.isEmpty) {
      _showSnack('没搜到相关内容');
      return;
    }
    // 列表已经弹完，这里把命中列表重新放进一个结果面板，方便逐条点跳转。
    await _showSearchResults(result);
  }

  String _searchScopeLabel() {
    if (_isLocalTxt) return 'TXT：搜整本';
    if (_isOnline) return '在线书：搜整本（逐章加载）';
    if (_isLocalEpub) return 'EPUB：搜整本';
    if (_isLocalPdf) return 'PDF：搜全书各页';
    return '只搜已加载的内容';
  }

  /// 按当前阅读模式执行一次搜索，返回命中列表。
  Future<List<BookSearchHit>> _runBookSearch(String keyword) async {
    final String word = keyword.trim();
    if (word.isEmpty) return const <BookSearchHit>[];
    if (_isLocalEpub || _isLocalPdf) {
      // v3.13：整本搜索走 WebView 里的 searchAll（EPUB 逐个章节 / PDF 逐页，最多 60 条）。
      final List<ReaderSearchHit> hits = _isLocalEpub
          ? await _epubKey.currentState?.searchAll(word) ?? const <ReaderSearchHit>[]
          : await _pdfKey.currentState?.searchAll(word) ?? const <ReaderSearchHit>[];
      if (hits.isNotEmpty) {
        return <BookSearchHit>[
          for (final ReaderSearchHit hit in hits)
            BookSearchHit(
              offset: hit.index,
              snippet: _hitWithLocation(
                hit.snippet,
                page: hit.page,
                chapter: hit.chapter,
                href: hit.href,
                title: hit.chapterTitle,
              ),
              page: hit.page,
              href: hit.href,
              chapter: hit.chapter,
            ),
        ];
      }
      // 兜底：整本搜不到 / 页面脚本还没就绪 → 退回当前页 / 节。
      final List<ReaderSearchHit> only = _isLocalEpub
          ? await _epubKey.currentState?.searchText(word) ?? const <ReaderSearchHit>[]
          : await _pdfKey.currentState?.searchText(word) ?? const <ReaderSearchHit>[];
      return <BookSearchHit>[
        for (final ReaderSearchHit hit in only)
          BookSearchHit(offset: hit.index, snippet: hit.snippet),
      ];
    }
    if (_isOnline) {
      // v3.13：在线书整本搜索（逐章加载，最多 60 条）。
      return _searchOnlineAllChapters(word);
    }
    if (_isLocalTxt) {
      return _labelHits(searchTextInBook(_fullText, word));
    }
    return const <BookSearchHit>[];
  }

  /// 给 EPUB / PDF 的命中片段加上「第 N 节 / 第 N 页」前缀（EPUB 有节标题时优先用节标题，和跳过去后页面上看到的一致）。
  String _hitWithLocation(
    String snippet, {
    int page = 0,
    int chapter = -1,
    String href = '',
    String title = '',
  }) {
    if (page > 0) return '第 $page 页：$snippet';
    if (title.isNotEmpty) return '$title：$snippet';
    if (chapter >= 0 || href.isNotEmpty) return '第 ${chapter + 1} 节：$snippet';
    return snippet;
  }

  /// v3.13：在线书整本搜索——逐章取正文搜（当前章优先），最多 60 条。
  Future<List<BookSearchHit>> _searchOnlineAllChapters(String word) async {
    final int total = _totalChapters > 0 ? _totalChapters : (_chapterIndex + 1);
    final List<BookSearchHit> hits = <BookSearchHit>[];
    if (_chapterContent.isNotEmpty) {
      final String title = _chapterTitle.isNotEmpty ? _chapterTitle : '第 ${_chapterIndex + 1} 章';
      for (final BookSearchHit h in searchTextInBook(_chapterContent, word, limit: 60)) {
        hits.add(BookSearchHit(offset: h.offset, snippet: '$title：${h.snippet}', chapter: _chapterIndex));
      }
    }
    for (int i = 0; i < total && hits.length < 60; i++) {
      if (i == _chapterIndex) continue;
      if (i > 0 && i % 10 == 0 && mounted) {
        _showSnack('正在搜第 ${i + 1}/$total 章，已找到 ${hits.length} 处…');
      }
      final _ChapterData? data = _chapterCache[i] ?? await _fetchChapter(i);
      if (data == null || !mounted || _disposed) continue;
      if (data.content.isEmpty) continue;
      final String title = data.title.isNotEmpty ? data.title : '第 ${i + 1} 章';
      for (final BookSearchHit h in searchTextInBook(data.content, word, limit: 60 - hits.length)) {
        hits.add(BookSearchHit(offset: h.offset, snippet: '$title：${h.snippet}', chapter: i));
      }
    }
    return hits;
  }

  /// v3.13：跳到在线书的指定章节（整本搜索命中在别的章节时用），[offset] 是命中的字符偏移。
  Future<void> _goToOnlineChapter(int index, {int offset = -1}) async {
    if (!_isOnline || _chapterLoading) return;
    if (index < 0 || (_totalChapters > 0 && index >= _totalChapters)) return;
    final TtsService tts = TtsService.instance;
    if (tts.state != TtsState.idle) {
      await tts.stop();
      if (!mounted || _disposed) return;
    }
    _progressTimer?.cancel();
    _progressTimer = null;
    _pendingProgress = _onlineProgressParams();
    unawaited(_flushProgress());
    final _ChapterData? cached = _chapterCache[index];
    setState(() => _chapterLoading = cached == null);
    final _ChapterData? data = cached ?? await _fetchChapter(index);
    if (!mounted || _disposed) return;
    setState(() => _chapterLoading = false);
    if (data == null) {
      _showSnack('加载章节失败：${_lastFetchError.isEmpty ? '未知错误' : _lastFetchError}');
      return;
    }
    _chapterCache[index] = data;
    double pct = 0;
    if (offset >= 0 && data.content.isNotEmpty) {
      pct = _clampDouble(offset / data.content.length, 0.0, 1.0);
    }
    _applyChapter(data, scrollPercent: pct);
    _scheduleProgress(_onlineProgressParams(), immediate: true);
    unawaited(_preloadNextChapter());
  }

  /// 取某段正文里偏移 [offset] 所属的章节名（TXT 用目录切章结果）。
  String _chapterTitleForOffset(int offset) {
    if (_isLocalTxt && _txtChapters.isNotEmpty) {
      final int idx = chapterIndexOf(_txtChapters, offset);
      return _txtChapters[idx].title;
    }
    return _bookTitle;
  }

  /// 给命中列表补上章节名，界面上一行就能看出这是哪一章的命中。
  List<BookSearchHit> _labelHits(List<BookSearchHit> hits) => <BookSearchHit>[
        for (final BookSearchHit hit in hits)
          BookSearchHit(
            offset: hit.offset,
            snippet: '${_chapterTitleForOffset(hit.offset)}：${hit.snippet}',
          ),
      ];

  /// 把命中列表弹成结果面板，点一条就跳过去。
  Future<void> _showSearchResults(List<BookSearchHit> hits) async {
    final int? selected = await showModalBottomSheet<int>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _BookSearchResultSheet(
        palette: _palette,
        scope: _searchScopeLabel(),
        snippets: <String>[for (final BookSearchHit h in hits) h.snippet],
        onPick: (int index) => Navigator.of(ctx).pop(index),
      ),
    );
    if (selected == null || !mounted) return;
    if (selected < 0 || selected >= hits.length) return;
    _jumpToSearchHit(hits[selected]);
  }

  /// 跳到某个命中位置：TXT 用分页定位；在线书切到该章；EPUB / PDF 用现有 goTo。
  void _jumpToSearchHit(BookSearchHit hit) {
    if (_isLocalTxt) {
      final TxtPaginator? p = _paginator;
      if (p == null || p.pageCount == 0) return;
      final int page = p.getPageForOffset(hit.offset);
      setState(() {
        _pageIndex = page;
        _pendingAnchor = p.pageAt(page).start;
        _txtOffset = p.pageAt(page).start;
      });
      _scheduleProgress(_currentProgressParams(), immediate: true);
      return;
    }
    if (_isOnline) {
      final int chapter = hit.chapter >= 0 ? hit.chapter : _chapterIndex;
      if (chapter != _chapterIndex) {
        unawaited(_goToOnlineChapter(chapter, offset: hit.offset));
        return;
      }
      _pendingScrollPercent = hit.offset > 0 && _chapterContent.isNotEmpty
          ? (hit.offset / _chapterContent.length).clamp(0.0, 1.0)
          : 0.0;
      setState(() {});
      _scheduleProgress(_currentProgressParams());
      return;
    }
    if (_isLocalPdf && hit.page > 0) {
      unawaited(_pdfKey.currentState?.goToPage(hit.page));
      _showSnack('已跳到第 ${hit.page} 页');
      return;
    }
    if (_isLocalEpub && hit.chapter >= 0) {
      // v3.13：用书脊序号跳（epub.js 对 href 字符串的处理在实测里会落回第一节）。
      unawaited(_epubKey.currentState?.goToChapter(hit.chapter));
      _showSnack('已跳到命中所在章节');
      return;
    }
    if (_isLocalEpub && hit.href.isNotEmpty) {
      unawaited(_epubKey.currentState?.goToCfi(hit.href));
      _showSnack('已跳到命中所在章节');
      return;
    }
    _showSnack('已定位到该处（同一节 / 页内）');
  }

  // ---------------------------------------------------------------- 换源

  /// 设置朗读倍速（播放面板滑条回调）：改速立即生效并持久化。
  ///
  /// 直接存 0.5–2.0 的浮点（`tts_rate`），不再用旧的「×180 存、÷180 读」口径。
  Future<void> _applyTtsRate(double rate) async {
    final double clamped = rate.clamp(TtsService.minRate, TtsService.maxRate);
    _ttsRate = clamped;
    unawaited(TtsService.instance.setRate(clamped));
    _queueSettings(<String, dynamic>{'tts_rate': clamped});
    if (mounted) setState(() {});
  }

  // ----------------------------------------------------------- 换源（更多菜单）

  /// 换源：用当前书名在已启用的前 5 个书源里搜，合并去重后弹列表。
  Future<void> _openSourceSwitch() async {
    final String title = _bookTitle.isNotEmpty ? _bookTitle : _headerTitle;
    if (title.isEmpty) {
      _showSnack('没有可用的书名，无法换源');
      return;
    }
    final List<Map<String, dynamic>> sources = await _enabledSources();
    if (!mounted) return;
    if (sources.isEmpty) {
      _showSnack('没有已启用的书源');
      return;
    }
    // 一次只查前 5 个源，每个源限时 15 秒，避免卡死。
    final List<Map<String, dynamic>> targets = sources.length > 5
        ? sources.sublist(0, 5)
        : sources;
    _showSnack('正在搜索 ${targets.length} 个书源…');
    final List<List<SourceSwitchCandidate>> perSource = <List<SourceSwitchCandidate>>[
      for (final Map<String, dynamic> source in targets)
        await _searchOneSource(source, title),
    ];
    if (!mounted) return;
    final List<SourceSwitchCandidate> candidates =
        mergeSourceCandidates(perSource);
    if (candidates.isEmpty) {
      _showSnack('这些书源里没搜到「$title」');
      return;
    }
    await _pickSourceCandidate(candidates);
  }

  /// 取已启用的书源列表（只留 id / 名，失败静默返回空）。
  Future<List<Map<String, dynamic>>> _enabledSources() async {
    try {
      final Map<String, dynamic> res = await widget.bridge.call('sources.list');
      if (res['ok'] != true || res['items'] is! List) return const <Map<String, dynamic>>[];
      final List<Map<String, dynamic>> out = <Map<String, dynamic>>[];
      for (final Object? raw in res['items'] as List<dynamic>) {
        if (raw is! Map) continue;
        final Map<String, dynamic> item = _asMap(raw);
        if (item['enabled'] == false) continue;
        final String id = _text(item['id']);
        if (id.isEmpty) continue;
        out.add(<String, dynamic>{
          'id': id,
          'name': _text(item['name'], fallback: id),
        });
      }
      return out;
    } catch (_) {
      return const <Map<String, dynamic>>[];
    }
  }

  /// 在单个书源里搜书名，最多取前 5 条；失败静默返回空。
  Future<List<SourceSwitchCandidate>> _searchOneSource(
    Map<String, dynamic> source,
    String keyword,
  ) async {
    final String sid = _text(source['id']);
    final String sname = _text(source['name'], fallback: sid);
    try {
      final Map<String, dynamic> res = await widget.bridge.call(
        'sources.search',
        <String, dynamic>{'source_id': sid, 'keyword': keyword},
      ).timeout(const Duration(seconds: 15));
      if (res['ok'] != true || res['items'] is! List) {
        return const <SourceSwitchCandidate>[];
      }
      final List<SourceSwitchCandidate> out = <SourceSwitchCandidate>[];
      for (final Object? raw in res['items'] as List<dynamic>) {
        if (out.length >= 5) break;
        if (raw is! Map) continue;
        final Map<String, dynamic> item = _asMap(raw);
        final String bookTitle = _text(item['title']);
        if (bookTitle.isEmpty) continue;
        out.add(SourceSwitchCandidate(
          sourceId: sid,
          sourceName: sname,
          title: bookTitle,
          author: _text(item['author']),
          bookUrl: _text(item['book_url']),
          lastChapter: _text(item['last_chapter']),
          keyword: keyword,
        ));
      }
      return out;
    } catch (_) {
      // 单源超时 / 失败都静默跳过。
      return const <SourceSwitchCandidate>[];
    }
  }

  /// 换源候选列表：选一个后写回书架条目并重新从第 1 章开始。
  Future<void> _pickSourceCandidate(List<SourceSwitchCandidate> candidates) async {
    final SourceSwitchCandidate? picked = await showModalBottomSheet<SourceSwitchCandidate>(
      context: context,
      isScrollControlled: true,
      backgroundColor: _palette.panel,
      shape: const RoundedRectangleBorder(
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
      ),
      builder: (BuildContext ctx) => _BookSearchResultSheet(
        palette: _palette,
        scope: '在 ${candidates.length} 个书源里找到 ${candidates.length} 本',
        snippets: <String>[
          for (final SourceSwitchCandidate c in candidates)
            '${c.title}${c.author.isEmpty ? '' : ' · ${c.author}'}'
                '${c.lastChapter.isEmpty ? '' : ' · ${c.lastChapter}'}\n来源：${c.sourceName}',
        ],
        onPick: (int index) => Navigator.of(ctx).pop(candidates[index]),
      ),
    );
    if (picked == null || !mounted) return;
    await _applySourceSwitch(picked);
  }

  /// 把选中的换源候选写进书架，然后重新加载目录、从第 1 章开始。
  Future<void> _applySourceSwitch(SourceSwitchCandidate candidate) async {
    final int? id = _bookId;
    if (id == null || id <= 0) {
      _showSnack('这本书还没加入书架，无法换源');
      return;
    }
    final Map<String, dynamic> patch = <String, dynamic>{
      'id': id,
      'source_id': candidate.sourceId,
      'source_url': candidate.bookUrl,
    };
    if (candidate.title.isNotEmpty) patch['title'] = candidate.title;
    if (candidate.author.isNotEmpty) patch['author'] = candidate.author;
    try {
      final Map<String, dynamic> res =
          await widget.bridge.call('bookshelf.update', patch);
      if (res['ok'] != true) {
        _showSnack('换源失败：${_text(res['error'], fallback: '未知错误')}');
        return;
      }
    } catch (error) {
      _showSnack('换源失败：$error');
      return;
    }
    // 重新加载：切到新书源 / 新地址，从第 1 章开始。
    _sourceId = candidate.sourceId;
    _bookUrl = candidate.bookUrl;
    _bookTitle = candidate.title.isNotEmpty ? candidate.title : _bookTitle;
    _bookAuthor = candidate.author.isNotEmpty ? candidate.author : _bookAuthor;
    _chapterTitles.clear();
    _tocLoaded = false;
    _tocLoading = false;
    _chapterContent = '';
    _chapterTitle = '';
    _chapterNextUrl = '';
    _chapterIndex = 0;
    _chapterPercent = 0;
    _totalChapters = 0;
    _requestedChapter = 0;
    if (mounted) {
      setState(() => _loading = true);
    }
    unawaited(_reloadAfterSourceSwitch());
  }

  /// 换源后重新拉目录与第一章（等价于在线模式重开一次）。
  Future<void> _reloadAfterSourceSwitch() async {
    try {
      await _loadToc();
      if (!mounted || _disposed) return;
      final _ChapterData? data = await _fetchChapter(0);
      if (!mounted || _disposed) return;
      if (data == null) {
        setState(() {
          _loading = false;
          _error = '换源后加载失败：${_lastFetchError.isEmpty ? '未知错误' : _lastFetchError}';
        });
        return;
      }
      _applyChapter(data, scrollPercent: 0);
      setState(() => _loading = false);
      _scheduleProgress(_onlineProgressParams(), immediate: true);
      _showSnack('已换源：${data.title}');
    } catch (error) {
      if (mounted && !_disposed) {
        setState(() {
          _loading = false;
          _error = '换源后加载失败：$error';
        });
      }
    }
  }

  /// 亮度遮罩（只覆盖阅读内容区，不遮挡菜单）。
  Widget? _buildDimmer() {
    if (_config.lightMode != ReaderLightMode.overlay) return null;
    final double overlay = (1.0 - _config.brightness).clamp(0.0, 1.0) * 0.85;
    if (overlay <= 0.01) return null;
    return Positioned.fill(
      child: IgnorePointer(
        child: ColoredBox(color: Colors.black.withOpacity(overlay)),
      ),
    );
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  String _formatClock() {
    final DateTime now = _clockNow ?? DateTime.now();
    String two(int v) => v.toString().padLeft(2, '0');
    return '${two(now.hour)}:${two(now.minute)}';
  }

  String _formatStamp() {
    final DateTime now = DateTime.now();
    String two(int v) => v.toString().padLeft(2, '0');
    return '${now.month}/${now.day} ${two(now.hour)}:${two(now.minute)}';
  }

  /// 电量：走原生 `MethodChannel("dailybooks/battery")`（`MainActivity` 里实现），
  /// 每 [batteryRefreshInterval] 刷新一次；取不到就保持 `null`（界面不显示电量）。
  void _refreshBattery() {
    _batteryTimer?.cancel();
    _batteryTimer = Timer.periodic(batteryRefreshInterval, (_) => unawaited(_readBattery()));
    unawaited(_readBattery());
  }

  Future<void> _readBattery() async {
    try {
      final double? level = await readBatteryLevel();
      if (_disposed) return;
      final double? current = _battery;
      if (level != null && (current == null || (current - level).abs() > 0.001)) {
        _battery = level;
        if (mounted) setState(() {});
      }
    } catch (_) {
      // 通道未就绪 / 非 Android：保持为空，界面不显示电量。
    }
  }

  @override
  Widget build(BuildContext context) {
    final Color background = _palette.background;
    return Scaffold(
      backgroundColor: background,
      body: Stack(
        children: <Widget>[
          Positioned.fill(
            child: Column(
              children: <Widget>[
                Expanded(child: _buildBody()),
                if (_autoPlaying)
                  Container(
                    color: _palette.panel,
                    padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
                    alignment: Alignment.center,
                    child: Text(
                      '自动阅读中（点屏幕暂停）',
                      style: TextStyle(fontSize: 11, color: _palette.muted),
                    ),
                  ),
              ],
            ),
          ),
          // 点击层放在最上层：正文里的 SelectionArea 会吞掉点击，放在下面收不到点击。
          Positioned.fill(
            child: _tapArea(
              MediaQuery.of(context).size.width,
              MediaQuery.of(context).size.height,
            ),
          ),
          if (_buildDimmer() != null) _buildDimmer()!,
          if (_menuVisible) ...<Widget>[
            Positioned(top: 0, left: 0, right: 0, child: _buildTopBar()),
            Positioned(bottom: 0, left: 0, right: 0, child: _buildBottomBar()),
          ],
        ],
      ),
    );
  }
}

// ------------------------------------------------------------------ 私有数据类

class _ChapterData {
  const _ChapterData({
    required this.index,
    required this.title,
    required this.content,
    required this.nextUrl,
  });

  final int index;
  final String title;
  final String content;
  final String nextUrl;
}

class _PageInfo {
  const _PageInfo({required this.page, required this.total, required this.percent});

  final int page;
  final int total;
  final double percent;
}

class _ToolButton {
  const _ToolButton(this.icon, this.label, this.action);

  final IconData icon;
  final String label;
  final FutureOr<void> Function() action;
}

class _BookmarkSheet extends StatelessWidget {
  const _BookmarkSheet({required this.bookmarks, required this.palette});

  final List<Bookmark> bookmarks;
  final ReaderPalette palette;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    return DraggableScrollableSheet(
      initialChildSize: 0.7,
      minChildSize: 0.4,
      maxChildSize: 0.94,
      expand: false,
      builder: (BuildContext ctx, ScrollController scrollController) {
        return Column(
          children: <Widget>[
            Center(
              child: Container(
                width: 38,
                height: 4,
                margin: const EdgeInsets.only(top: 8, bottom: 4),
                decoration: BoxDecoration(
                  color: palette.border,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 2, 16, 8),
              child: Row(
                children: <Widget>[
                  Text('书签',
                      style: TextStyle(
                          fontSize: 16, fontWeight: FontWeight.w700, color: palette.foreground)),
                  const Spacer(),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text('关闭', style: TextStyle(color: palette.muted, fontSize: 13)),
                  ),
                ],
              ),
            ),
            Expanded(
              child: ListView.builder(
                controller: scrollController,
                itemCount: bookmarks.length,
                itemBuilder: (BuildContext ctx, int i) {
                  final Bookmark bookmark = bookmarks[i];
                  return InkWell(
                    onTap: () => Navigator.of(context).pop(i),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                      decoration: BoxDecoration(
                        border: Border(bottom: BorderSide(color: palette.border)),
                      ),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          Text(
                            bookmark.chapterTitle.isEmpty
                                ? bookmark.title
                                : bookmark.chapterTitle,
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(fontSize: 13.5, color: palette.foreground),
                          ),
                          const SizedBox(height: 3),
                          Text(
                            bookmark.summary.isEmpty
                                ? '第 ${bookmark.pageIndex + 1} 页 · ${bookmark.time}'
                                : bookmark.summary,
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                            style: TextStyle(fontSize: 11.5, color: palette.muted, height: 1.4),
                          ),
                        ],
                      ),
                    ),
                  );
                },
              ),
            ),
            SizedBox(height: bottom),
          ],
        );
      },
    );
  }
}

/// 听书面板的通用底部列表（音色 / 朗读引擎 / 定时关闭共用）。
class _TtsListSheet extends StatelessWidget {
  const _TtsListSheet({
    required this.palette,
    required this.title,
    required this.labels,
    required this.onPick,
    this.hint = '',
    this.subLabels = const <String>[],
    this.selected = const <int>[],
  });

  final ReaderPalette palette;
  final String title;
  final String hint;
  final List<String> labels;
  final List<String> subLabels;
  final List<int> selected;
  final void Function(int index) onPick;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    return DraggableScrollableSheet(
      initialChildSize: 0.55,
      minChildSize: 0.3,
      maxChildSize: 0.9,
      expand: false,
      builder: (BuildContext ctx, ScrollController scrollController) {
        return Column(
          children: <Widget>[
            Center(
              child: Container(
                width: 38,
                height: 4,
                margin: const EdgeInsets.only(top: 8, bottom: 4),
                decoration: BoxDecoration(
                  color: palette.border,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 2, 16, 4),
              child: Row(
                children: <Widget>[
                  Text(title,
                      style: TextStyle(
                          fontSize: 16, fontWeight: FontWeight.w700, color: palette.foreground)),
                  const Spacer(),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text('关闭', style: TextStyle(color: palette.muted, fontSize: 13)),
                  ),
                ],
              ),
            ),
            if (hint.isNotEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(16, 0, 16, 2),
                child: Text(hint,
                    style: TextStyle(fontSize: 11.5, color: palette.muted, height: 1.4)),
              ),
            Expanded(
              child: ListView.builder(
                controller: scrollController,
                itemCount: labels.length,
                itemBuilder: (BuildContext ctx, int i) {
                  final bool isPicked = selected.contains(i);
                  final String sub =
                      i < subLabels.length && subLabels[i].isNotEmpty ? subLabels[i] : '';
                  return InkWell(
                    onTap: () => onPick(i),
                    child: Container(
                      padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
                      decoration: BoxDecoration(
                        border: Border(bottom: BorderSide(color: palette.border)),
                      ),
                      child: Row(
                        children: <Widget>[
                          Expanded(
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              children: <Widget>[
                                Text(labels[i],
                                    maxLines: 1,
                                    overflow: TextOverflow.ellipsis,
                                    style: TextStyle(
                                        fontSize: 13.5, color: palette.foreground)),
                                if (sub.isNotEmpty)
                                  Text(sub,
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(fontSize: 11.5, color: palette.muted)),
                              ],
                            ),
                          ),
                          Icon(
                            isPicked ? Icons.radio_button_checked : Icons.radio_button_off,
                            size: 20,
                            color: isPicked ? palette.foreground : palette.muted,
                          ),
                        ],
                      ),
                    ),
                  );
                },
              ),
            ),
            SizedBox(height: bottom),
          ],
        );
      },
    );
  }
}

/// 听书播放面板（底部）：替换原「听书」弹出菜单。
///
/// 四行：① 上一章 / 上一段 / 播放暂停 / 停止 / 下一段 / 下一章；
/// ② 倍速滑条 0.5–2.0（改速立即生效）；③ 定时关闭（显示剩余）；④ 音色 / 朗读引擎。
///
/// 界面靠 [ListenableBuilder] 监听 [TtsService]（`notifyListeners` 驱动），
/// 不再靠定时 `setState`；顶部一行显示「当前段前 20 字」。
class _TtsPanel extends StatelessWidget {
  const _TtsPanel({
    required this.palette,
    required this.onPickVoice,
    required this.onPickEngine,
    required this.onPickSleep,
    required this.onStep,
    required this.onChapter,
    required this.onPlayPause,
    required this.onStop,
    required this.onRate,
  });

  final ReaderPalette palette;
  final VoidCallback onPickVoice;
  final VoidCallback onPickEngine;
  final void Function(int minutes) onPickSleep;

  /// 上一段 / 下一段（`delta` -1 / +1）。
  final Future<void> Function(int delta) onStep;

  /// 上一章 / 下一章（`delta` -1 / +1）。
  final Future<void> Function(int delta) onChapter;

  final Future<void> Function() onPlayPause;

  final Future<void> Function() onStop;

  /// 倍速滑条改速（立即生效 + 持久化）。
  final Future<void> Function(double value) onRate;

  /// 定时关闭可选项（分钟）。
  static const List<int> sleepOptions = <int>[0, 5, 10, 15, 30, 60, 90, 180];

  @override
  Widget build(BuildContext context) {
    final TtsService tts = TtsService.instance;
    return ListenableBuilder(
      listenable: tts,
      builder: (BuildContext context, Widget? child) {
        final bool speaking = tts.state == TtsState.speaking;
        final bool paused = tts.state == TtsState.paused;
        final String preview = _paragraphPreview(tts);
        final String title = _panelTitle(tts);
        return DraggableScrollableSheet(
          initialChildSize: 0.62,
          minChildSize: 0.34,
          maxChildSize: 0.9,
          expand: false,
          builder: (BuildContext ctx, ScrollController scrollController) {
            return Column(
              children: <Widget>[
                Center(
                  child: Container(
                    width: 38,
                    height: 4,
                    margin: const EdgeInsets.only(top: 8, bottom: 4),
                    decoration: BoxDecoration(
                      color: palette.border,
                      borderRadius: BorderRadius.circular(2),
                    ),
                  ),
                ),
                // 第 0 行：书名 · 章节名 + 当前段前 20 字。
                Padding(
                  padding: const EdgeInsets.fromLTRB(16, 2, 16, 8),
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: <Widget>[
                      Text(
                        title,
                        maxLines: 1,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(
                            fontSize: 14.5,
                            fontWeight: FontWeight.w700,
                            color: palette.foreground),
                      ),
                      const SizedBox(height: 3),
                      Text(
                        preview.isEmpty
                            ? (tts.isIdle ? '点「播放」开始朗读当前章' : '已停止')
                            : preview,
                        maxLines: 2,
                        overflow: TextOverflow.ellipsis,
                        style: TextStyle(fontSize: 12, color: palette.muted, height: 1.4),
                      ),
                      if (!tts.isIdle && tts.paragraphCount > 0) ...<Widget>[
                        const SizedBox(height: 2),
                        Text(
                          '第 ${_paragraphNo(tts)}/${tts.paragraphCount} 段',
                          style: TextStyle(fontSize: 11, color: palette.muted),
                        ),
                      ],
                    ],
                  ),
                ),
                // 第 1 行：上一章 / 上一段 / 播放暂停 / 停止 / 下一段 / 下一章。
                Padding(
                  padding: const EdgeInsets.symmetric(horizontal: 8),
                  child: Row(
                    mainAxisAlignment: MainAxisAlignment.spaceEvenly,
                    children: <Widget>[
                      _ctrlButton(ctx, Icons.skip_previous, '上一章',
                          () => unawaited(onChapter(-1))),
                      _ctrlButton(ctx, Icons.replay_5, '上一段',
                          () => unawaited(onStep(-1))),
                      _ctrlButton(
                          ctx,
                          speaking ? Icons.pause_circle : Icons.play_circle,
                          speaking ? '暂停' : '播放',
                          () => unawaited(onPlayPause())),
                      _ctrlButton(ctx, Icons.stop_circle, '停止',
                          () => unawaited(onStop())),
                      _ctrlButton(ctx, Icons.forward_5, '下一段',
                          () => unawaited(onStep(1))),
                      _ctrlButton(ctx, Icons.skip_next, '下一章',
                          () => unawaited(onChapter(1))),
                    ],
                  ),
                ),
                const SizedBox(height: 8),
                // 第 2 行：倍速滑条 0.5–2.0（改速立即生效）。
                _rateRow(tts.rate),
                const SizedBox(height: 6),
                // 第 3 行：定时关闭。
                _sleepRow(tts),
                const SizedBox(height: 6),
                // 第 4 行：音色 / 朗读引擎。
                _voiceEngineRow(tts),
                if (paused)
                  const Padding(
                    padding: EdgeInsets.only(top: 6),
                    child: Text('已暂停：点「播放」从当前段重读',
                        style: TextStyle(fontSize: 11, color: Color(0xFF8A8A7E))),
                  ),
                const SizedBox(height: 8),
                SizedBox(height: MediaQuery.of(context).padding.bottom),
              ],
            );
          },
        );
      },
    );
  }

  /// 面板标题：「书名 · 章节名」。
  String _panelTitle(TtsService tts) {
    final String title = tts.notificationTitle;
    return title.isEmpty ? '听书' : title;
  }

  /// 当前段前 20 字。
  String _paragraphPreview(TtsService tts) {
    final TtsParagraph? p = tts.highlightedParagraph ?? tts.currentParagraph;
    if (p == null) return '';
    final String text = p.text.replaceAll(RegExp(r'\s+'), ' ').trim();
    if (text.isEmpty) return '';
    return text.length <= 20 ? text : '${text.substring(0, 20)}…';
  }

  /// 当前段的序号（从 1 开始；超出段数时取段数）。
  int _paragraphNo(TtsService tts) {
    final int index = tts.currentParagraphIndex ?? 0;
    final int count = tts.paragraphCount;
    if (count <= 0) return index + 1;
    return index.clamp(0, count - 1) + 1;
  }

  /// 单个控制按钮（图标 + 文字）。
  Widget _ctrlButton(
    BuildContext ctx,
    IconData icon,
    String label,
    VoidCallback onTap,
  ) {
    return GestureDetector(
      onTap: onTap,
      behavior: HitTestBehavior.opaque,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Icon(icon, size: 24, color: palette.foreground),
          const SizedBox(height: 3),
          Text(label, style: TextStyle(fontSize: 10.5, color: palette.muted)),
        ],
      ),
    );
  }

  /// 倍速滑条：拖动即改速（经 [onRate] 立即生效并持久化）。
  Widget _rateRow(double current) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Row(
        children: <Widget>[
          Text('倍速', style: TextStyle(fontSize: 12, color: palette.muted)),
          const SizedBox(width: 10),
          Expanded(
            child: SliderTheme(
              data: SliderThemeData(
                trackHeight: 3,
                activeTrackColor: palette.foreground,
                inactiveTrackColor: palette.border,
                thumbColor: palette.foreground,
                overlayColor: palette.border.withOpacity(0.4),
                thumbShape: const RoundSliderThumbShape(enabledThumbRadius: 8),
              ),
              child: Slider(
                value: current.clamp(TtsService.minRate, TtsService.maxRate),
                min: TtsService.minRate,
                max: TtsService.maxRate,
                divisions: 30,
                label: '${current.toStringAsFixed(1)}x',
                onChanged: (double value) => unawaited(onRate(value)),
              ),
            ),
          ),
          Text('${current.toStringAsFixed(1)}x',
              style: TextStyle(fontSize: 12.5, color: palette.foreground)),
        ],
      ),
    );
  }

  /// 定时关闭：关闭 / 5 / 10 / 15 / 30 / 60 / 90 / 180 分钟，显示剩余。
  Widget _sleepRow(TtsService tts) {
    final String remaining = tts.sleepTimerText;
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              Text('定时关闭', style: TextStyle(fontSize: 12, color: palette.muted)),
              const Spacer(),
              Text(
                remaining.isEmpty ? '未开启' : remaining,
                style: TextStyle(fontSize: 12, color: palette.muted),
              ),
            ],
          ),
          const SizedBox(height: 4),
          Wrap(
            spacing: 6,
            runSpacing: 6,
            children: <Widget>[
              for (final int m in sleepOptions)
                ChoiceChip(
                  label: Text(m == 0 ? '关闭' : '$m 分钟'),
                  labelStyle:
                      TextStyle(fontSize: 11.5, color: palette.foreground),
                  selected: m > 0 &&
                      (remaining.isNotEmpty ||
                          tts.sleepRemaining?.inMinutes == m),
                  showCheckmark: false,
                  onSelected: (_) => onPickSleep(m),
                ),
            ],
          ),
        ],
      ),
    );
  }

  /// 音色 / 朗读引擎（沿用现有列表选择器）。
  Widget _voiceEngineRow(TtsService tts) {
    return Padding(
      padding: const EdgeInsets.symmetric(horizontal: 16),
      child: Row(
        children: <Widget>[
          Expanded(
            child: _pickChip(
              label: '音色${tts.voice.isEmpty ? '' : '：${tts.voice}'}',
              onTap: onPickVoice,
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: _pickChip(
              label: '朗读引擎${tts.engine.isEmpty ? '：系统默认' : '：$tts.engine'}',
              onTap: onPickEngine,
            ),
          ),
        ],
      ),
    );
  }

  Widget _pickChip({required String label, required VoidCallback onTap}) {
    return GestureDetector(
      onTap: onTap,
      child: Container(
        padding: const EdgeInsets.symmetric(vertical: 9, horizontal: 12),
        decoration: BoxDecoration(
          border: Border.all(color: palette.border),
          borderRadius: BorderRadius.circular(8),
        ),
        child: Row(
          children: <Widget>[
            Expanded(
              child: Text(
                label,
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 12.5, color: palette.foreground),
              ),
            ),
            const Icon(Icons.chevron_right, size: 16),
          ],
        ),
      ),
    );
  }
}
class _BookSearchSheet extends StatefulWidget {
  const _BookSearchSheet({
    required this.palette,
    required this.scope,
    required this.onSearch,
  });

  final ReaderPalette palette;
  final String scope;
  final Future<List<BookSearchHit>?> Function(String keyword) onSearch;

  @override
  State<_BookSearchSheet> createState() => _BookSearchSheetState();
}

class _BookSearchSheetState extends State<_BookSearchSheet> {
  final TextEditingController _controller = TextEditingController();
  bool _searching = false;

  @override
  void dispose() {
    _controller.dispose();
    super.dispose();
  }

  Color get _ink => widget.palette.foreground;
  Color get _muted => widget.palette.muted;
  Color get _line => widget.palette.border;
  Color get _surface => widget.palette.background;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    // 输入框自动聚焦会弹出键盘：把面板整体抬到键盘上方，否则面板被键盘盖住看不见。
    final double keyboard = MediaQuery.of(context).viewInsets.bottom;
    return Padding(
      padding: EdgeInsets.fromLTRB(16, 10, 16, 12 + bottom + keyboard),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: <Widget>[
          Row(
            children: <Widget>[
              Text('书内搜索',
                  style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: _ink)),
              const Spacer(),
              TextButton(
                onPressed: () => Navigator.of(context).pop(),
                child: Text('关闭', style: TextStyle(color: _muted, fontSize: 13)),
              ),
            ],
          ),
          Text(widget.scope,
              style: TextStyle(fontSize: 11.5, color: _muted, height: 1.4)),
          const SizedBox(height: 10),
          Row(
            children: <Widget>[
              Expanded(
                child: Container(
                  height: 40,
                  decoration: BoxDecoration(
                    color: _surface,
                    borderRadius: BorderRadius.circular(10),
                    border: Border.all(color: _line),
                  ),
                  child: TextField(
                    controller: _controller,
                    autofocus: true,
                    style: TextStyle(fontSize: 13.5, color: _ink),
                    decoration: const InputDecoration(
                      isDense: true,
                      contentPadding: EdgeInsets.symmetric(horizontal: 12),
                      border: InputBorder.none,
                    ),
                    onSubmitted: (String value) => _doSearch(value),
                  ),
                ),
              ),
              const SizedBox(width: 10),
              SizedBox(
                width: 88,
                height: 40,
                child: FilledButton(
                  onPressed: _searching ? null : () => _doSearch(_controller.text),
                  style: FilledButton.styleFrom(
                    backgroundColor: _ink,
                    foregroundColor: _surface,
                    padding: const EdgeInsets.symmetric(horizontal: 12),
                  ),
                  child: Text(_searching ? '搜索中' : '搜索',
                      style: const TextStyle(fontSize: 13)),
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Future<void> _doSearch(String keyword) async {
    final String word = keyword.trim();
    if (word.isEmpty) return;
    setState(() => _searching = true);
    try {
      final List<BookSearchHit>? hits = await widget.onSearch(word);
      if (!mounted || hits == null) return;
      Navigator.of(context).pop(hits);
    } finally {
      if (mounted) setState(() => _searching = false);
    }
  }
}

/// 搜索结果 / 换源候选的结果列表：每条一行，点一条回传下标。
class _BookSearchResultSheet extends StatelessWidget {
  const _BookSearchResultSheet({
    required this.palette,
    required this.scope,
    required this.snippets,
    required this.onPick,
  });

  final ReaderPalette palette;
  final String scope;
  final List<String> snippets;
  final void Function(int index) onPick;

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    return DraggableScrollableSheet(
      initialChildSize: 0.62,
      minChildSize: 0.32,
      maxChildSize: 0.92,
      expand: false,
      builder: (BuildContext ctx, ScrollController scrollController) {
        return Column(
          children: <Widget>[
            Center(
              child: Container(
                width: 38,
                height: 4,
                margin: const EdgeInsets.only(top: 8, bottom: 4),
                decoration: BoxDecoration(
                  color: palette.border,
                  borderRadius: BorderRadius.circular(2),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 2, 16, 8),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(
                    snippets.isEmpty ? '没有结果' : '共 ${snippets.length} 条结果',
                    style: TextStyle(
                        fontSize: 16, fontWeight: FontWeight.w700, color: palette.foreground),
                  ),
                  Text(scope, style: TextStyle(fontSize: 11.5, color: palette.muted)),
                ],
              ),
            ),
            Expanded(
              child: snippets.isEmpty
                  ? const SizedBox.shrink()
                  : ListView.builder(
                      controller: scrollController,
                      itemCount: snippets.length,
                      itemBuilder: (BuildContext ctx, int i) {
                        return InkWell(
                          onTap: () => onPick(i),
                          child: Container(
                            padding:
                                const EdgeInsets.symmetric(horizontal: 16, vertical: 10),
                            decoration: BoxDecoration(
                              border: Border(bottom: BorderSide(color: palette.border)),
                            ),
                            child: Text(
                              snippets[i],
                              maxLines: 3,
                              overflow: TextOverflow.ellipsis,
                              style: TextStyle(
                                  fontSize: 13, color: palette.foreground, height: 1.45),
                            ),
                          ),
                        );
                      },
                    ),
            ),
            SizedBox(height: bottom),
          ],
        );
      },
    );
  }
}

// ------------------------------------------------------------------ 工具函数/// 音量键监听器：用 `RawKeyboard` 的 key 事件实现音量键翻页，不新增依赖。
///
/// Android 的音量键走系统音量事件，Flutter 的 `RawKeyEvent` 只能拿到
/// `audioVolumeUp` / `audioVolumeDown` 的逻辑键（若系统未拦截）。
class _KeyboardKeyboardListener {
  final List<Function(RawKeyEvent)> _listeners = <Function(RawKeyEvent)>[];
  bool _attached = false;

  void add(Function(RawKeyEvent) listener) {
    _listeners.add(listener);
    if (!_attached) {
      _attached = true;
      RawKeyboard.instance.addListener(_dispatch);
    }
  }

  void _dispatch(RawKeyEvent event) {
    for (final Function(RawKeyEvent) listener in _listeners) {
      listener(event);
    }
  }

  void dispose() {
    if (_attached) {
      _attached = false;
      RawKeyboard.instance.removeListener(_dispatch);
    }
    _listeners.clear();
  }
}

Map<String, dynamic> _asMap(Object? raw) {
  if (raw is Map<String, dynamic>) return raw;
  if (raw is Map) {
    return <String, dynamic>{
      for (final MapEntry<Object?, Object?> entry in raw.entries) '${entry.key}': entry.value,
    };
  }
  return const <String, dynamic>{};
}

String _text(Object? raw, {String fallback = ''}) {
  if (raw == null) return fallback;
  final String value = '$raw'.trim();
  return value.isEmpty ? fallback : value;
}

int _int(Object? raw) {
  if (raw is int) return raw;
  if (raw is num) return raw.toInt();
  if (raw is String) return int.tryParse(raw.trim()) ?? 0;
  return 0;
}

double _double(Object? raw, double fallback) {
  if (raw is num) {
    final double value = raw.toDouble();
    return value.isFinite ? value : fallback;
  }
  if (raw is String) {
    final double? parsed = double.tryParse(raw.trim());
    return (parsed != null && parsed.isFinite) ? parsed : fallback;
  }
  return fallback;
}

double _clampDouble(double value, double min, double max) {
  if (!value.isFinite) return min;
  if (value < min) return min;
  if (value > max) return max;
  return value;
}

double _normalizePercent(double raw) {
  if (!raw.isFinite || raw <= 0) return 0;
  final double value = raw > 1.0 ? raw / 100.0 : raw;
  return value > 1.0 ? 1.0 : value;
}

/// 读 `tts_rate` 设置：新口径直接是 0.5–2.0 浮点；老口径是 ×180 的「字/分」，
/// 值 > 2.0 时按 180 字/分为基准反算，读出来仍是正常倍速。
double _readTtsRate(double raw) {
  if (!raw.isFinite) return 1.0;
  final double value = raw > 2.0 ? raw / 180.0 : raw;
  return _clampDouble(value, TtsService.minRate, TtsService.maxRate);
}

String _guessFormat(String path) {
  final String lower = path.toLowerCase();
  final int dot = lower.lastIndexOf('.');
  if (dot < 0 || dot >= lower.length - 1) return '';
  return lower.substring(dot + 1);
}

bool _looksLikeCfi(String value) {
  final String v = value.trim();
  if (v.isEmpty) return false;
  return v.startsWith('epubcfi(') || v.startsWith('/');
}