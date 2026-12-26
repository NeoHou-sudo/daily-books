import 'dart:async';
import 'dart:convert';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter/gestures.dart' show TapUpDetails;
import 'package:flutter/material.dart';
import 'package:flutter/painting.dart' show TextScaler;
import 'package:flutter/rendering.dart' show SelectionArea, SelectedContent;
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../reader/bookmarks.dart';
import '../reader/epub_pdf_view.dart';
import '../reader/page_turn.dart';
import '../reader/progress_sheet.dart';
import '../reader/reader_settings_sheet.dart';
import '../reader/reader_theme.dart';
import '../reader/toc_sheet.dart';
import '../reader/txt_chapters.dart';
import '../reader/txt_paginator.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../tts/tts_service.dart';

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

class _ReaderScreenState extends State<ReaderScreen> with WidgetsBindingObserver {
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
  bool _ttsAutoNext = true;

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

  /// 页脚（时间 + 页码）占的高度，分页时要扣掉，否则最后一行会被压住。
  static const double _footerHeight = 24;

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
  final ScrollController _scrollController = ScrollController();
  bool _hasPendingScroll = false;
  double _pendingScrollPercent = 0;
  bool _tocLoading = false;
  bool _tocLoaded = false;
  String _lastFetchError = '';

  // ---------------------------------------------------------------- 自动阅读 / 其它

  Timer? _autoTimer;
  bool _autoPlaying = false;
  Timer? _clockTimer;
  String _clock = '';
  double? _battery;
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

  bool get _scrollMode => _config.pageTurn.usesScroll ||
      (_config.tapMode == ReaderTapMode.scroll && !_isLocalEpub && !_isLocalPdf);

  ReaderPalette get _palette {
    if (_config.useCustomBackground) {
      final Color? custom = parseHexColor(_config.customBg);
      if (custom != null) {
        final ReaderPalette base = readerPaletteById(_config.paletteId);
        return base.copyWithBackground(custom);
      }
    }
    return readerPaletteById(_config.paletteId);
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
    _clock = _formatClock();
    _clockTimer = Timer.periodic(const Duration(seconds: 20), (_) {
      _clock = _formatClock();
    });
    _initFromWidget();
    unawaited(_boot());
  }

  @override
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    _keyboardListener.dispose();
    _scrollController.removeListener(_onScroll);
    _scrollController.dispose();
    _autoTimer?.cancel();
    _clockTimer?.cancel();
    _progressTimer?.cancel();
    _settingsTimer?.cancel();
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
      _bookmarks = BookmarkStore(await SharedPreferences.getInstance());
      await _loadBookmarks();
      if (_isOnline) {
        await _bootOnline();
      } else {
        await _bootLocal();
      }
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
    _ttsRate = _speedFromWpm(_double(settings['tts_rate'], 180));
    _ttsVoice = _text(settings['tts_voice']);
    _ttsAutoNext = settings['tts_auto_next'] != false;

    try {
      final TtsService tts = TtsService.instance;
      await tts.setRate(_ttsRate);
      tts.setAutoNext(_ttsAutoNext);
      if (_ttsVoice.isNotEmpty) {
        await tts.setVoice(_ttsVoice);
      }
    } catch (_) {}
    _applyOrientation();
    _applySystemUi();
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
    _fileBytes = null;
    _paginator = null;
    _paginatorKey = '';
    _pageIndex = 0;
    _pendingAnchor = null;
    _epubLocation = null;
    _pdfLocation = null;
    _error = '';

    if (_filePath.isEmpty) {
      setState(() {
        _loading = false;
        _error = '这本书没有本地文件路径，无法打开。';
      });
      return;
    }
    if (_format != 'txt' && _format != 'epub' && _format != 'pdf') {
      final String label = _format.isEmpty ? '未知' : '.$_format';
      setState(() {
        _loading = false;
        _error = '暂不支持 $label 格式（当前支持 TXT / EPUB / PDF）。';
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
      _fullText = text;
      _txtChapters = splitTxtChapters(text, bookTitle: _bookTitle);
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
      final String title =
          rawTitle.isNotEmpty ? rawTitle : (_chapterTitles[index] ?? '第 ${index + 1} 章');
      final String content = res['content'] is String
          ? res['content'] as String
          : (res['content'] == null ? '' : '${res['content']}');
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

  /// 章节预加载：当前章加载完成后静默取下一章（失败不影响阅读）。
  Future<void> _preloadNextChapter() async {
    if (!_isOnline || _disposed) return;
    if (!_canGoNext) return;
    await _fetchChapter(_chapterIndex + 1, chapterUrl: _chapterNextUrl);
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

    setState(() => _chapterLoading = true);
    final String nextUrl = delta > 0 ? _chapterNextUrl : '';
    final _ChapterData? data = await _fetchChapter(target, chapterUrl: nextUrl);
    if (!mounted || _disposed) return;
    setState(() => _chapterLoading = false);
    if (data == null) {
      _showSnack('加载章节失败：${_lastFetchError.isEmpty ? '未知错误' : _lastFetchError}');
      return;
    }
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
  }

  /// 应用新的阅读配置（字号 / 行距 / 背景 / 翻页方式…），并重排分页。
  Future<void> _applyConfig(ReaderConfig config) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await config.persist(prefs);
    _config = config;
    // 保持引擎侧的三项同步，避免设置页 / 其它入口读到旧值。
    _queueSettings(<String, dynamic>{
      'reader_theme': config.paletteId,
      'reader_font_size': config.fontSize,
      'reader_line_height': config.lineHeight,
    });
    _paginatorKey = '';
    _rebuildWebKeys();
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
        statusBarIconBrightness: _config.paletteId == 'dark' ||
                _config.paletteId == 'pure_black'
            ? Brightness.light
            : Brightness.dark,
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
      ),
      palette: _palette,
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

  Future<void> _openToc() async {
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
      time: _clock.isEmpty ? _formatClock() : _clock,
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
      ContextMenuButtonItem(
        label: '搜索',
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

  Future<void> _startTts() async {
    if (_isOnline && _chapterLoading) return;
    final TtsService tts = TtsService.instance;
    final String text = _isOnline
        ? _chapterContent.trim()
        : (_isLocalTxt ? _fullText.trim() : '');
    if (text.isEmpty) {
      if (_isLocalTxt || _isOnline) {
        _showSnack('当前章节没有可朗读的正文');
      } else {
        _showSnack('EPUB / PDF 暂不支持朗读，请在 TXT 或在线章节中使用');
      }
      return;
    }
    await tts.setRate(_ttsRate);
    tts.setAutoNext(_ttsAutoNext);
    if (_ttsVoice.isNotEmpty) {
      await tts.setVoice(_ttsVoice);
    }
    if (_disposed || !mounted) return;
    if (_isOnline) {
      final TtsItem item = TtsItem(
        chapterIndex: _chapterIndex,
        title: _chapterTitle.isEmpty ? _bookTitle : _chapterTitle,
        text: text,
      );
      await tts.speakQueue(<TtsItem>[item],
          autoNext: _ttsAutoNext, onChapterEnd: _ttsLoadNextChapter);
    } else {
      final TtsItem item = TtsItem(
        chapterIndex: 0,
        title: _bookTitle.isEmpty ? '正文' : _bookTitle,
        text: text,
      );
      await tts.speakQueue(<TtsItem>[item], autoNext: false);
    }
  }

  Future<TtsItem?> _ttsLoadNextChapter(int finishedIndex, TtsItem finished) async {
    if (!_isOnline || _disposed) return null;
    final int nextIndex = finishedIndex + 1;
    if (_totalChapters > 0) {
      if (nextIndex >= _totalChapters) return null;
    } else if (_chapterNextUrl.isEmpty) {
      return null;
    }
    final _ChapterData? data = await _fetchChapter(nextIndex, chapterUrl: _chapterNextUrl);
    if (data == null || _disposed || !mounted) return null;
    final TtsService tts = TtsService.instance;
    if (tts.state != TtsState.speaking || !tts.autoNext) return null;
    final String text = data.content.trim();
    if (text.isEmpty) return null;
    _progressTimer?.cancel();
    _progressTimer = null;
    _pendingProgress = null;
    _applyChapter(data, scrollPercent: 0);
    _scheduleProgress(_onlineProgressParams(), immediate: true);
    return TtsItem(chapterIndex: data.index, title: data.title, text: text);
  }

  void _onMainTtsPressed(TtsService tts, TtsState state) {
    if (state == TtsState.speaking) {
      unawaited(tts.pause());
    } else if (state == TtsState.paused) {
      unawaited(tts.resume());
    } else {
      unawaited(_startTts());
    }
  }

  String _ttsStatusText(TtsService tts, TtsState state) {
    if (state == TtsState.idle) {
      if (_isOnline) return '可朗读当前章';
      if (_isLocalTxt) return '可朗读全文';
      return 'EPUB/PDF 暂不支持朗读';
    }
    final String title = tts.currentTitle;
    final int pct = (tts.progress * 100).round().clamp(0, 100).toInt();
    final String prefix = state == TtsState.paused ? '已暂停' : '朗读中';
    return title.isEmpty ? '$prefix $pct%' : '$prefix · $title $pct%';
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
    });
    _scheduleProgress(_currentProgressParams());
  }

  bool _prevPage() {
    if (_isOnline) {
      if (_canGoPrev) unawaited(_goChapter(-1));
      return _canGoPrev;
    }
    if (_isLocalTxt) {
      final int page = _pageIndex;
      _turnTxtPage(-1);
      return page != _pageIndex;
    }
    if (_isLocalEpub) {
      unawaited(_epubKey.currentState?.prevPage());
      return true;
    }
    if (_isLocalPdf) {
      unawaited(_pdfKey.currentState?.prevPage());
      return true;
    }
    return false;
  }

  bool _nextPage() {
    if (_isOnline) {
      if (_canGoNext) unawaited(_goChapter(1));
      return _canGoNext;
    }
    if (_isLocalTxt) {
      final int page = _pageIndex;
      _turnTxtPage(1);
      return page != _pageIndex;
    }
    if (_isLocalEpub) {
      unawaited(_epubKey.currentState?.nextPage());
      return true;
    }
    if (_isLocalPdf) {
      unawaited(_pdfKey.currentState?.nextPage());
      return true;
    }
    return false;
  }

  void _onEpubProgress(ReaderLocation loc) {
    if (_disposed) return;
    if (mounted) setState(() => _epubLocation = loc);
    _scheduleProgress(_currentProgressParams());
  }

  void _onPdfProgress(ReaderLocation loc) {
    if (_disposed) return;
    if (mounted) setState(() => _pdfLocation = loc);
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
        fontWeight: FontWeight.w400,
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

  /// 点击区域：左 1/3 上一页、右 1/3 下一页、中间 1/3 呼出 / 收起菜单。
  /// 点击区域可配置为「左右翻页 / 上下翻页」。
  Widget _tapArea(double width, double height, {Widget? child}) {
    return GestureDetector(
      behavior: HitTestBehavior.opaque,
      // 左右滑动跟手翻页：滑过屏宽 15% 或甩动速度够快就翻页。
      onHorizontalDragStart: (DragStartDetails _) => _dragDx = 0,
      onHorizontalDragUpdate: (DragUpdateDetails details) {
        _dragDx += details.primaryDelta ?? details.delta.dx;
      },
      onHorizontalDragEnd: (DragEndDetails details) {
        final double dx = _dragDx;
        _dragDx = 0;
        if (_scrollMode) return;
        final double velocity = details.primaryVelocity ?? 0;
        if (dx > width * 0.15 || velocity > 300) {
          _prevPage();
        } else if (dx < -width * 0.15 || velocity < -300) {
          _nextPage();
        }
      },
      onTapUp: (TapUpDetails details) {
        final double dx = details.localPosition.dx;
        final double dy = details.localPosition.dy;
        if (_config.tapMode == ReaderTapMode.scroll) {
          if (_scrollMode) {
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
          // 非滚动模式下「上下翻页」只按纵向位置翻页。
          if (dy < height / 2) {
            _prevPage();
          } else {
            _nextPage();
          }
          return;
        }
        if (dx < width * 0.33) {
          _prevPage();
        } else if (dx > width * 0.66) {
          _nextPage();
        } else {
          _toggleMenu();
        }
      },
      child: child ?? const SizedBox.expand(),
    );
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
              _footerHeight,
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
      final String display = paginator
          .pageText(idx)
          .replaceFirst(RegExp(r'[\r\n]+$'), '');
      final Widget page = Padding(
        padding: _contentPadding(),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            Expanded(
              child: Align(
                alignment: Alignment.topLeft,
                child: SelectionArea(
                  focusNode: _focusFor(idx),
                  onSelectionChanged: _onTextChanged,
                  contextMenuBuilder: _selectionMenuBuilder,
                  child: ReaderText(
                    text: display,
                    style: style,
                    config: _config,
                    paraSpacing: _config.paragraphSpacing,
                  ),
                ),
              ),
            ),
            _pageFooter(idx, paginator.pageCount),
          ],
        ),
      );
      return PageTurnPage(
        child: page,
        turn: _config.pageTurn,
        pageId: idx,
        direction: _turnDirection,
        // 每页自带底色：翻页时新旧两页不会透出彼此的字（之前就是这样出重影）。
        background: _palette.background,
        perspective: 0.25,
      );
    });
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
              ),
            ],
          ),
        ),
      ),
    );
  }

  Widget _buildOnlineReader() {
    final TextStyle style = _textStyle();
    final String content = _chapterContent.isEmpty ? '（本章暂无正文）' : _chapterContent;
    return Padding(
      padding: _contentPadding(),
      child: Stack(
        children: <Widget>[
          SingleChildScrollView(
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
                          fontFamily:
                              readerFontById(_config.fontId).family.isEmpty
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
                  ),
                  const SizedBox(height: 120),
                ],
              ),
            ),
          ),
          if (_chapterLoading)
            Positioned.fill(
              child: Container(
                color: const Color(0x33000000),
                alignment: Alignment.center,
                child: const CircularProgressIndicator(color: kPrimary),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildEpubReader() {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    return Padding(
      padding: _safeInsets(),
      child: EpubReaderView(
        key: _epubKey,
        fileBytes: bytes,
        initialCfi: _epubInitialCfi,
        onProgress: _onEpubProgress,
        backgroundColorHex: _palette.hexBackground,
        foregroundColorHex: _palette.hexForeground,
        fontSize: _config.fontSize,
        lineHeight: _config.lineHeight,
      ),
    );
  }

  Widget _buildPdfReader() {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    return Padding(
      padding: _safeInsets(),
      child: PdfReaderView(
        key: _pdfKey,
        fileBytes: bytes,
        initialPage: _pdfInitialPage,
        onProgress: _onPdfProgress,
        backgroundColorHex: _palette.hexBackground,
        foregroundColorHex: _palette.hexForeground,
      ),
    );
  }

  // ---------------------------------------------------------------- 菜单

  Widget _buildTopBar() {
    final Color ink = _foreground;
    return Container(
      color: _palette.panel,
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
    }
  }

  Widget _buildBottomBar() {
    final Color ink = _foreground;
    final List<_ToolButton> tools = <_ToolButton>[
      _ToolButton(Icons.list_alt, '目录', _openToc),
      _ToolButton(Icons.track_changes, '进度', _openProgress),
      _ToolButton(Icons.headphones, '听书', () => _openTtsPanel()),
      _ToolButton(
        Icons.nights_stay,
        '夜间',
        () {
          final bool dark = _palette.isDark;
          unawaited(_applyConfig(_config
            ..paletteId = dark ? 'warm' : 'dark'
            ..customBg = ''));
        },
      ),
      _ToolButton(Icons.settings, '设置', _openSettings),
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

  Future<void> _openTtsPanel() async {
    final TtsService tts = TtsService.instance;
    final List<PopupMenuEntry<String>> items = <PopupMenuEntry<String>>[
      const PopupMenuItem<String>(value: 'play', child: Text('播放当前章')),
      const PopupMenuItem<String>(value: 'pause', child: Text('暂停')),
      const PopupMenuItem<String>(value: 'stop', child: Text('停止')),
      const PopupMenuItem<String>(value: 'rate', child: Text('语速')),
      PopupMenuItem<String>(
        value: 'auto',
        child: Text(_ttsAutoNext ? '自动下一章：开' : '自动下一章：关'),
      ),
    ];
    final String? picked = await showMenu<String>(
      context: context,
      position: RelativeRect.fromLTRB(0, 320, 320, 0),
      items: items,
    );
    if (picked == null || !mounted) return;
    switch (picked) {
      case 'play':
        await _startTts();
      case 'pause':
        await tts.pause();
      case 'stop':
        await tts.stop();
      case 'rate':
        _cycleTtsRate();
      case 'auto':
        _ttsAutoNext = !_ttsAutoNext;
        tts.setAutoNext(_ttsAutoNext);
        _queueSettings(<String, dynamic>{'tts_auto_next': _ttsAutoNext});
    }
  }

  void _cycleTtsRate() {
    const List<double> options = <double>[0.75, 1.0, 1.25, 1.5, 2.0];
    int idx = 0;
    double best = double.infinity;
    for (int i = 0; i < options.length; i++) {
      final double diff = (options[i] - _ttsRate).abs();
      if (diff < best) {
        best = diff;
        idx = i;
      }
    }
    final double next = options[(idx + 1) % options.length];
    _ttsRate = next;
    unawaited(TtsService.instance.setRate(next));
    _queueSettings(<String, dynamic>{'tts_rate': (next * 180).roundToDouble()});
    if (mounted) setState(() {});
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
    final DateTime now = DateTime.now();
    String two(int v) => v.toString().padLeft(2, '0');
    return '${two(now.hour)}:${two(now.minute)}';
  }

  String _formatStamp() {
    final DateTime now = DateTime.now();
    String two(int v) => v.toString().padLeft(2, '0');
    return '${now.month}/${now.day} ${two(now.hour)}:${two(now.minute)}';
  }

  /// 电量：不新增第三方依赖时无法直接读取，这里保持为空（界面不显示电量）。
  /// 页码 / 百分比 / 时间是必须项，已在上层保证。
  void _refreshBattery() {
    _battery = null;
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

// ------------------------------------------------------------------ 工具函数

/// 音量键监听器：用 `RawKeyboard` 的 key 事件实现音量键翻页，不新增依赖。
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

double _speedFromWpm(double wpm) {
  if (!wpm.isFinite || wpm <= 0) return 1.0;
  double multiplier = wpm / 180.0;
  multiplier = _clampDouble(multiplier, TtsService.minRate, TtsService.maxRate);
  return (multiplier * 20).round() / 20.0;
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