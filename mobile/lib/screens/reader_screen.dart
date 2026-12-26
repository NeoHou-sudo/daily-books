import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/gestures.dart' show TapUpDetails;
import 'package:flutter/material.dart';
import 'package:flutter/painting.dart' show TextScaler;

import '../reader/epub_pdf_view.dart';
import '../reader/txt_paginator.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../tts/tts_service.dart';

/// 阅读页：同时支持「本地书」与「书源在线章节」两种模式。
///
/// 本地书（`book` 传入书架条目 `BookshelfEntry` 的 JSON）：
/// - `txt`：用 [TxtPaginator] 按容器尺寸自绘分页，点左右区域或底部按钮翻页，
///   进度按字符偏移 + 页码保存到 `bookshelf.progress`；
/// - `epub` / `pdf`：`reader.read_file` 取文件字节，交给 [EpubReaderView] /
///   [PdfReaderView]（WebView + 本地 epub.js / PDF.js），进度按 CFI / 页码保存。
///
/// 在线章节（传 `sourceId` + `bookUrl` + `chapter`）：
/// - `sources.book_info` / `sources.toc` 取书名与目录，`sources.content` 按
///   `chapter_index` 取正文；支持上一章 / 下一章与「加入书架」。
///
/// 通用能力：
/// - 顶栏：主题（暖纸 / 浅色 / 护眼 / 夜间）、字号加减、行距切换，读
///   `settings.reader_*` 并回写 `settings.update`；
/// - 底部：TTS 工具条（播放当前章 / 暂停 / 继续 / 停止、语速、自动下一章）；
///   在线模式开启自动下一章时，用 `sources.content` 加载下一章续读；
/// - 进度节流保存（`bookshelf.progress`）与阅读时长（`bookshelf.session.start/end`）。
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

  /// 可选的书籍标题 / 作者（不传时在线模式会调 `sources.book_info` 补全）。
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

  String _readerTheme = 'warm';
  double _fontSize = 18;
  double _lineHeight = 1.8;
  bool _ttsAutoNext = true;
  double _ttsRate = 1.0;
  String _ttsVoice = '';
  final Map<String, dynamic> _pendingSettings = <String, dynamic>{};
  Timer? _settingsTimer;

  // ---------------------------------------------------------------- TXT 分页

  TxtPaginator? _paginator;
  String _paginatorKey = '';
  int _pageIndex = 0;
  int _initialTxtOffset = 0;
  int? _pendingAnchor;
  bool _paginationRefreshScheduled = false;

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

  _ReaderPalette get _palette => _themes[_readerTheme] ?? _themes['warm']!;

  String get _headerTitle {
    if (_isOnline) {
      if (_bookTitle.isNotEmpty) return _bookTitle;
      if (_chapterTitle.isNotEmpty) return _chapterTitle;
      return '在线章节';
    }
    return _bookTitle.isNotEmpty ? _bookTitle : '阅读';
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
    _initFromWidget();
    _boot();
  }

  @override
  void dispose() {
    _disposed = true;
    WidgetsBinding.instance.removeObserver(this);
    _scrollController.removeListener(_onScroll);
    _scrollController.dispose();
    _progressTimer?.cancel();
    _settingsTimer?.cancel();
    _flushBeforeClose();
    unawaited(_endSession());
    unawaited(_flushSettings());
    unawaited(TtsService.instance.stop());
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
    }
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
  }

  // ---------------------------------------------------------------- 启动

  Future<void> _boot() async {
    if (_booting || _disposed) return;
    _booting = true;
    if (mounted && (!_loading || _error.isNotEmpty)) {
      setState(() {
        _loading = true;
        _error = '';
      });
    } else {
      _loading = true;
      _error = '';
    }
    try {
      await _loadSettings();
      if (!mounted || _disposed) return;
      if (_isOnline) {
        await _bootOnline();
      } else {
        await _bootLocal();
      }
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
    try {
      final Map<String, dynamic> res = await widget.bridge.call('settings.get');
      if (res['ok'] == true) {
        final Map<String, dynamic> s = _asMap(res['settings']);
        final String theme = _text(s['reader_theme'], fallback: 'warm');
        _readerTheme = _themes.containsKey(theme) ? theme : 'warm';
        _fontSize = _clampDouble(_double(s['reader_font_size'], 18), 12, 36);
        _lineHeight = _clampDouble(_double(s['reader_line_height'], 1.8), 1.2, 2.8);
        _ttsAutoNext = s['tts_auto_next'] != false;
        _ttsRate = _speedFromWpm(_double(s['tts_rate'], 180));
        _ttsVoice = _text(s['tts_voice']);
      }
    } catch (_) {}

    // 应用 TTS 配置；这里只写参数，不启动引擎。
    try {
      final TtsService tts = TtsService.instance;
      await tts.setRate(_ttsRate);
      tts.setAutoNext(_ttsAutoNext);
      if (_ttsVoice.isNotEmpty) {
        await tts.setVoice(_ttsVoice);
      }
    } catch (_) {}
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
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '这本书没有本地文件路径，无法打开。';
        });
      }
      return;
    }
    if (_format != 'txt' && _format != 'epub' && _format != 'pdf') {
      final String label = _format.isEmpty ? '未知' : '.$_format';
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '暂不支持 $label 格式（当前支持 TXT / EPUB / PDF）。';
        });
      }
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
      _initialTxtOffset = _resolveTxtInitialOffset(text);
      _paginator = null;
      _paginatorKey = '';
      _pageIndex = 0;
      _pendingAnchor = _initialTxtOffset > 0 ? _initialTxtOffset : null;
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
    // 从书架打开（带 book 条目或 bookId）且停在第一章时，如果进度已读到后面则续读；
    // 从书源目录明确点某一章（传 sourceId/bookUrl/chapter）时始终以传入章节为准。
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
    _scheduleProgress(_onlineProgressParams(), immediate: true);
  }

  Future<void> _resolveOnlineMeta() async {
    // 1) 书详情：只在书名缺失时请求，避免打开书架/搜索结果时重复联网抓取。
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
    // 2) 书架里是否已有这本书（决定 book_id、可保存进度、是否显示“已在书架”）。
    if (_bookId == null) {
      await _findShelfEntry();
    }
    // 3) 已有书架的读取上次进度（恢复章节 / 章内滚动位置）。
    if (_bookId != null && _bookId! > 0) {
      await _loadSavedProgress(_bookId);
    }
  }

  Future<void> _findShelfEntry() async {
    try {
      bool matched = await _scanShelfForEntry(_bookTitle);
      if (!matched && _bookTitle.isNotEmpty) {
        // 标题搜索可能因书名略有差异搜不到，退回全量按 source_id + book_url 匹配。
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
          if (c['is_volume'] == true) continue;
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
        // next_url 失效时回退到按章节序号重新取一次。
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
    // 离开当前章前立刻落一次进度。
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
    if (!mounted || _disposed) return;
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
      });
    }
    unawaited(_startSession());
    _scheduleProgress(_onlineProgressParams(), immediate: true);
    _showSnack('已加入书架');
  }

  void _onScroll() {
    if (!_isOnline || _disposed || _loading) return;
    if (!_scrollController.hasClients) return;
    final double max = _scrollController.position.maxScrollExtent;
    final double px = _scrollController.offset;
    final double next = max <= 0 ? 1.0 : (px / max).clamp(0.0, 1.0).toDouble();
    if ((next - _chapterPercent).abs() < 0.004) return;
    _chapterPercent = next;
    _scheduleProgress(_onlineProgressParams());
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

  void _cycleTheme() {
    final int idx = _themeOrder.indexOf(_readerTheme);
    final String next = _themeOrder[(idx + 1) % _themeOrder.length];
    setState(() {
      _readerTheme = next;
      // 让 WebView 里的 EPUB/PDF 也能换背景色，同时保留当前阅读位置。
      if (_isLocalEpub) _epubKey = GlobalKey<EpubReaderViewState>();
      if (_isLocalPdf) _pdfKey = GlobalKey<PdfReaderViewState>();
    });
    _queueSettings(<String, dynamic>{'reader_theme': next});
  }

  void _changeFontSize(int delta) {
    final double next = _clampDouble(_fontSize + delta, 12, 36);
    if ((next - _fontSize).abs() < 0.01) return;
    setState(() => _fontSize = next);
    _queueSettings(<String, dynamic>{'reader_font_size': next});
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _disposed) return;
      if (_isLocalEpub) {
        _epubKey.currentState?.setTypography(_fontSize, _lineHeight);
      } else if (_isLocalTxt) {
        _scheduleProgress(_currentProgressParams());
      }
    });
  }

  void _cycleLineHeight() {
    const List<double> options = <double>[1.5, 1.8, 2.1, 2.4];
    int idx = 0;
    double best = double.infinity;
    for (int i = 0; i < options.length; i++) {
      final double diff = (options[i] - _lineHeight).abs();
      if (diff < best) {
        best = diff;
        idx = i;
      }
    }
    final double next = options[(idx + 1) % options.length];
    setState(() => _lineHeight = next);
    _queueSettings(<String, dynamic>{'reader_line_height': next});
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || _disposed) return;
      if (_isLocalEpub) {
        _epubKey.currentState?.setTypography(_fontSize, _lineHeight);
      } else if (_isLocalTxt) {
        _scheduleProgress(_currentProgressParams());
      }
    });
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
    setState(() => _ttsRate = next);
    unawaited(TtsService.instance.setRate(next));
    _queueSettings(<String, dynamic>{'tts_rate': (next * 180).roundToDouble()});
  }

  void _toggleAutoNext() {
    final bool next = !_ttsAutoNext;
    setState(() => _ttsAutoNext = next);
    TtsService.instance.setAutoNext(next);
    _queueSettings(<String, dynamic>{'tts_auto_next': next});
  }

  // ---------------------------------------------------------------- TTS

  Future<void> _startTts() async {
    if (_isOnline && _chapterLoading) return;
    final TtsService tts = TtsService.instance;
    final String text = _isOnline ? _chapterContent.trim() : (_isLocalTxt ? _fullText.trim() : '');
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
      await tts.speakQueue(
        <TtsItem>[item],
        autoNext: _ttsAutoNext,
        onChapterEnd: _ttsLoadNextChapter,
      );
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

  // ---------------------------------------------------------------- TXT 分页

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
    // 分页发生在 LayoutBuilder 的 layout 阶段，此时底部页码栏已经按旧状态构建过；
    // 下一帧刷新一次，让「上一页/下一页」和页码立刻显示正确。
    if (!_paginationRefreshScheduled) {
      _paginationRefreshScheduled = true;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _paginationRefreshScheduled = false;
        if (mounted && !_disposed) setState(() {});
      });
    }
  }

  void _turnTxtPage(int delta) {
    final TxtPaginator? p = _paginator;
    if (p == null || p.pageCount == 0) return;
    final int next = _pageIndex + delta;
    if (next < 0 || next >= p.pageCount) return;
    setState(() {
      _pageIndex = next;
      _pendingAnchor = p.pageAt(next).start;
    });
    _scheduleProgress(_currentProgressParams());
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

  // ---------------------------------------------------------------- 界面

  TextStyle _textStyle(_ReaderPalette palette) => TextStyle(
        inherit: false,
        fontSize: _fontSize,
        height: _lineHeight,
        color: palette.foreground,
        fontWeight: FontWeight.w400,
        letterSpacing: 0,
      );

  List<Widget> _buildAppBarActions(_ReaderPalette palette) {
    Widget barButton({
      required String tooltip,
      required VoidCallback? onPressed,
      required IconData icon,
    }) {
      return IconButton(
        tooltip: tooltip,
        onPressed: onPressed,
        icon: Icon(
          icon,
          size: 22,
          color: onPressed == null ? palette.muted : palette.foreground,
        ),
        padding: EdgeInsets.zero,
        constraints: BoxConstraints.tightFor(width: 38, height: 40),
      );
    }

    final List<Widget> actions = <Widget>[];
    if (_isOnline) {
      actions.add(barButton(
        tooltip: _bookId == null ? '加入书架' : '已在书架',
        onPressed: (_bookId == null && !_adding) ? _addToShelf : null,
        icon: _bookId == null ? Icons.bookmark_add_outlined : Icons.bookmark_added,
      ));
    }
    actions.add(barButton(
      tooltip: '主题：${palette.label}（点击切换）',
      onPressed: _cycleTheme,
      icon: Icons.palette_outlined,
    ));
    actions.add(barButton(
      tooltip: '减小字号（当前 ${_fontSize.round()}）',
      onPressed: _fontSize <= 12 ? null : () => _changeFontSize(-1),
      icon: Icons.text_decrease,
    ));
    actions.add(barButton(
      tooltip: '增大字号（当前 ${_fontSize.round()}）',
      onPressed: _fontSize >= 36 ? null : () => _changeFontSize(1),
      icon: Icons.text_increase,
    ));
    actions.add(barButton(
      tooltip: '行距 ${_lineHeight.toStringAsFixed(1)}（点击切换）',
      onPressed: _cycleLineHeight,
      icon: Icons.format_line_spacing,
    ));
    return actions;
  }

  Widget _buildBody(_ReaderPalette palette) {
    if (_loading) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            const SizedBox(height: 12),
            Text('正在打开…', style: TextStyle(fontSize: 13, color: palette.muted)),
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
    if (_isOnline) return _buildOnlineReader(palette);
    if (_isLocalTxt) return _buildTxtReader(palette);
    if (_isLocalEpub) return _buildEpubReader(palette);
    if (_isLocalPdf) return _buildPdfReader(palette);
    return Center(
      child: Text('暂不支持打开这本书。', style: TextStyle(fontSize: 14, color: palette.muted)),
    );
  }

  Widget _buildTxtReader(_ReaderPalette palette) {
    if (_fullText.isEmpty) {
      return Center(
        child: Text('文件内容为空。', style: TextStyle(fontSize: 14, color: palette.muted)),
      );
    }
    final TextStyle style = _textStyle(palette);
    return Padding(
      padding: const EdgeInsets.fromLTRB(20, 12, 20, 12),
      child: LayoutBuilder(
        builder: (BuildContext context, BoxConstraints constraints) {
          final double pageW = constraints.maxWidth > 8 ? constraints.maxWidth : 300;
          final double pageH = constraints.maxHeight > 8 ? constraints.maxHeight : 400;
          _ensureTxtPaginator(pageW, pageH, style);
          final TxtPaginator? paginator = _paginator;
          if (paginator == null || paginator.pageCount == 0) {
            return Center(
              child: Text('文件内容为空。', style: TextStyle(fontSize: 14, color: palette.muted)),
            );
          }
          final int idx = _pageIndex < 0
              ? 0
              : (_pageIndex >= paginator.pageCount ? paginator.pageCount - 1 : _pageIndex);
          final String display = paginator.pageText(idx).replaceFirst(_trailingLineBreaks, '');
          return GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTapUp: (TapUpDetails details) {
              final double dx = details.localPosition.dx;
              if (dx < constraints.maxWidth * 0.3) {
                _turnTxtPage(-1);
              } else if (dx > constraints.maxWidth * 0.7) {
                _turnTxtPage(1);
              }
            },
            child: SizedBox(
              width: pageW,
              height: pageH,
              child: ClipRect(
                child: Align(
                  alignment: Alignment.topLeft,
                  child: Text(
                    display,
                    style: style,
                    softWrap: true,
                    textScaler: TextScaler.noScaling,
                  ),
                ),
              ),
            ),
          );
        },
      ),
    );
  }

  Widget _buildOnlineReader(_ReaderPalette palette) {
    final TextStyle style = _textStyle(palette);
    final String content = _chapterContent.isEmpty ? '（本章暂无正文）' : _chapterContent;
    return Stack(
      children: <Widget>[
        SingleChildScrollView(
          controller: _scrollController,
          padding: const EdgeInsets.fromLTRB(20, 14, 20, 28),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              if (_chapterTitle.isNotEmpty) ...<Widget>[
                Text(
                  _chapterTitle,
                  style: TextStyle(
                    fontSize: _fontSize + 5,
                    fontWeight: FontWeight.w700,
                    color: palette.foreground,
                    height: 1.4,
                  ),
                ),
                const SizedBox(height: 14),
              ],
              Text(content, style: style, softWrap: true),
            ],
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
    );
  }

  Widget _buildEpubReader(_ReaderPalette palette) {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    return EpubReaderView(
      key: _epubKey,
      fileBytes: bytes,
      initialCfi: _epubInitialCfi,
      onProgress: _onEpubProgress,
      backgroundColorHex: palette.hexBackground,
      foregroundColorHex: palette.hexForeground,
      fontSize: _fontSize,
      lineHeight: _lineHeight,
    );
  }

  Widget _buildPdfReader(_ReaderPalette palette) {
    final Uint8List? bytes = _fileBytes;
    if (bytes == null) return const SizedBox.shrink();
    return PdfReaderView(
      key: _pdfKey,
      fileBytes: bytes,
      initialPage: _pdfInitialPage,
      onProgress: _onPdfProgress,
      backgroundColorHex: palette.hexBackground,
      foregroundColorHex: palette.hexForeground,
    );
  }

  Widget _buildBottomBar(_ReaderPalette palette) {
    return Container(
      decoration: BoxDecoration(
        color: palette.panel,
        border: Border(top: BorderSide(color: palette.border)),
      ),
      child: SafeArea(
        top: false,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            if (_isOnline) _buildOnlineNav(palette),
            if (_isLocalTxt) _buildTxtNav(palette),
            if (_isLocalEpub) _buildEpubNav(palette),
            if (_isLocalPdf) _buildPdfNav(palette),
            _buildTtsBar(palette),
          ],
        ),
      ),
    );
  }

  Widget _buildTxtNav(_ReaderPalette palette) {
    final TxtPaginator? p = _paginator;
    final int total = p?.pageCount ?? 0;
    final int safeIndex = _pageIndex < 0 ? 0 : (_pageIndex >= total ? total - 1 : _pageIndex);
    final int current = total == 0 ? 0 : safeIndex + 1;
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
      child: Row(
        children: <Widget>[
          TextButton.icon(
            onPressed: current <= 1 ? null : () => _turnTxtPage(-1),
            icon: const Icon(Icons.chevron_left, size: 20),
            label: const Text('上一页'),
          ),
          Expanded(
            child: Text(
              total == 0 ? '' : '$current / $total',
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 12, color: palette.muted),
            ),
          ),
          TextButton.icon(
            onPressed: (total == 0 || current >= total) ? null : () => _turnTxtPage(1),
            icon: const Icon(Icons.chevron_right, size: 20),
            label: const Text('下一页'),
          ),
        ],
      ),
    );
  }

  Widget _buildOnlineNav(_ReaderPalette palette) {
    final String indicator = _totalChapters > 0
        ? '第 ${_chapterIndex + 1} / $_totalChapters 章'
        : '第 ${_chapterIndex + 1} 章';
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
      child: Row(
        children: <Widget>[
          TextButton.icon(
            onPressed: (_chapterLoading || !_canGoPrev) ? null : () => _goChapter(-1),
            icon: const Icon(Icons.chevron_left, size: 20),
            label: const Text('上一章'),
          ),
          Expanded(
            child: Column(
              mainAxisSize: MainAxisSize.min,
              children: <Widget>[
                Text(
                  _chapterTitle.isEmpty ? indicator : _chapterTitle,
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  textAlign: TextAlign.center,
                  style: TextStyle(
                    fontSize: 12,
                    fontWeight: FontWeight.w600,
                    color: palette.foreground,
                  ),
                ),
                Text(
                  indicator,
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 10.5, color: palette.muted),
                ),
              ],
            ),
          ),
          TextButton.icon(
            onPressed: (_chapterLoading || !_canGoNext) ? null : () => _goChapter(1),
            icon: const Icon(Icons.chevron_right, size: 20),
            label: const Text('下一章'),
          ),
        ],
      ),
    );
  }

  Widget _buildEpubNav(_ReaderPalette palette) {
    final double percent = _clampDouble(_epubLocation?.percent ?? 0.0, 0.0, 1.0);
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          LinearProgressIndicator(
            value: percent,
            minHeight: 2,
            color: kPrimary,
            backgroundColor: palette.border,
          ),
          Row(
            children: <Widget>[
              TextButton.icon(
                onPressed: () => _epubKey.currentState?.prevPage(),
                icon: const Icon(Icons.chevron_left, size: 20),
                label: const Text('上一页'),
              ),
              Expanded(
                child: Text(
                  '${(percent * 100).round()}%',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 12, color: palette.muted),
                ),
              ),
              TextButton.icon(
                onPressed: () => _epubKey.currentState?.nextPage(),
                icon: const Icon(Icons.chevron_right, size: 20),
                label: const Text('下一页'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildPdfNav(_ReaderPalette palette) {
    final int page = _pdfLocation?.page ?? _pdfInitialPage;
    final int total = _pdfLocation?.totalPages ?? 0;
    final double percent = total > 0 ? _clampDouble(page / total, 0.0, 1.0) : 0.0;
    return Padding(
      padding: const EdgeInsets.fromLTRB(8, 4, 8, 0),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          LinearProgressIndicator(
            value: percent,
            minHeight: 2,
            color: kPrimary,
            backgroundColor: palette.border,
          ),
          Row(
            children: <Widget>[
              TextButton.icon(
                onPressed: () => _pdfKey.currentState?.prevPage(),
                icon: const Icon(Icons.chevron_left, size: 20),
                label: const Text('上一页'),
              ),
              Expanded(
                child: Text(
                  total > 0 ? '$page / $total' : '第 $page 页',
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 12, color: palette.muted),
                ),
              ),
              TextButton.icon(
                onPressed: () => _pdfKey.currentState?.nextPage(),
                icon: const Icon(Icons.chevron_right, size: 20),
                label: const Text('下一页'),
              ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _buildTtsBar(_ReaderPalette palette) {
    final TtsService tts = TtsService.instance;
    return AnimatedBuilder(
      animation: tts,
      builder: (BuildContext context, Widget? child) {
        final TtsState state = tts.state;
        final bool canPlay = _isOnline
            ? (!_chapterLoading && _chapterContent.trim().isNotEmpty)
            : (_isLocalTxt && _fullText.trim().isNotEmpty);
        final bool mainEnabled = state != TtsState.idle || canPlay;
        final String mainTip = state == TtsState.speaking
            ? '暂停朗读'
            : (state == TtsState.paused ? '继续朗读' : '播放当前章');
        final IconData mainIcon =
            state == TtsState.speaking ? Icons.pause : Icons.play_arrow;
        return Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            if (tts.lastError.isNotEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(12, 4, 12, 0),
                child: Text(
                  tts.lastError,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: const TextStyle(fontSize: 11, color: kDanger),
                ),
              ),
            Row(
              children: <Widget>[
                IconButton(
                  tooltip: '停止朗读',
                  onPressed: state == TtsState.idle ? null : () => unawaited(tts.stop()),
                  icon: Icon(
                    Icons.stop_circle_outlined,
                    color: state == TtsState.idle ? palette.muted : palette.foreground,
                  ),
                ),
                IconButton(
                  tooltip: mainTip,
                  onPressed: mainEnabled ? () => _onMainTtsPressed(tts, state) : null,
                  icon: Icon(
                    mainIcon,
                    size: 30,
                    color: mainEnabled ? kPrimary : palette.muted,
                  ),
                ),
                TextButton(
                  onPressed: _cycleTtsRate,
                  child: Text(
                    '${_ttsRate.toStringAsFixed(2)}x',
                    style: TextStyle(fontSize: 13, color: palette.foreground),
                  ),
                ),
                IconButton(
                  tooltip: _ttsAutoNext ? '自动下一章：开' : '自动下一章：关',
                  onPressed: _toggleAutoNext,
                  icon: Icon(
                    Icons.skip_next,
                    color: _ttsAutoNext ? kPrimary : palette.muted,
                  ),
                ),
                Expanded(
                  child: Padding(
                    padding: const EdgeInsets.only(right: 12),
                    child: Text(
                      _ttsStatusText(tts, state),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      textAlign: TextAlign.end,
                      style: TextStyle(fontSize: 11, color: palette.muted),
                    ),
                  ),
                ),
              ],
            ),
          ],
        );
      },
    );
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  @override
  Widget build(BuildContext context) {
    final _ReaderPalette palette = _palette;
    return Scaffold(
      backgroundColor: palette.background,
      appBar: AppBar(
        backgroundColor: palette.background,
        foregroundColor: palette.foreground,
        elevation: 0,
        scrolledUnderElevation: 0,
        titleSpacing: 0,
        title: Text(
          _headerTitle,
          maxLines: 1,
          overflow: TextOverflow.ellipsis,
          style: TextStyle(fontSize: 15, fontWeight: FontWeight.w600, color: palette.foreground),
        ),
        actions: _buildAppBarActions(palette),
      ),
      body: Column(
        children: <Widget>[
          Expanded(child: _buildBody(palette)),
          if (!_loading && _error.isEmpty) _buildBottomBar(palette),
        ],
      ),
    );
  }
}

// ------------------------------------------------------------------ 数据类 / 工具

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

class _ReaderPalette {
  const _ReaderPalette({
    required this.label,
    required this.background,
    required this.panel,
    required this.border,
    required this.foreground,
    required this.muted,
    required this.hexBackground,
    required this.hexForeground,
  });

  final String label;
  final Color background;
  final Color panel;
  final Color border;
  final Color foreground;
  final Color muted;
  final String hexBackground;
  final String hexForeground;
}

const Map<String, _ReaderPalette> _themes = <String, _ReaderPalette>{
  'warm': _ReaderPalette(
    label: '暖纸',
    background: Color(0xFFF4EFE4),
    panel: Color(0xFFFBF7EE),
    border: Color(0xFFE3D8C4),
    foreground: Color(0xFF25322A),
    muted: Color(0xFF6B746C),
    hexBackground: '#F4EFE4',
    hexForeground: '#25322A',
  ),
  'light': _ReaderPalette(
    label: '浅色',
    background: Color(0xFFFFFFFF),
    panel: Color(0xFFFAFAFA),
    border: Color(0xFFE0E0E0),
    foreground: Color(0xFF1F1F1F),
    muted: Color(0xFF666666),
    hexBackground: '#FFFFFF',
    hexForeground: '#1F1F1F',
  ),
  'sepia': _ReaderPalette(
    label: '护眼',
    background: Color(0xFFF3E7CF),
    panel: Color(0xFFEFE1C4),
    border: Color(0xFFD8C7A4),
    foreground: Color(0xFF4A3B2A),
    muted: Color(0xFF7A6A55),
    hexBackground: '#F3E7CF',
    hexForeground: '#4A3B2A',
  ),
  'dark': _ReaderPalette(
    label: '夜间',
    background: Color(0xFF1C1D1B),
    panel: Color(0xFF242522),
    border: Color(0xFF343632),
    foreground: Color(0xFFD8D4C8),
    muted: Color(0xFF9A988F),
    hexBackground: '#1C1D1B',
    hexForeground: '#D8D4C8',
  ),
};

const List<String> _themeOrder = <String>['warm', 'light', 'sepia', 'dark'];

final RegExp _trailingLineBreaks = RegExp(r'[\r\n]+$');

Map<String, dynamic> _asMap(Object? raw) {
  if (raw is Map<String, dynamic>) return raw;
  if (raw is Map) {
    return <String, dynamic>{
      for (final MapEntry<Object?, Object?> entry in raw.entries)
        '${entry.key}': entry.value,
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
