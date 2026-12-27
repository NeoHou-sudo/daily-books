/// 听书服务：基于 `flutter_tts` 的播放队列 + 状态机。
///
/// 用法（全局单例，监听 [ChangeNotifier] 刷新界面）：
/// ```dart
/// final TtsService tts = TtsService.instance;
/// await tts.setRate(1.0);      // 1.0 = 正常语速
/// await tts.setVoice('zh-cn-x-...', locale: 'zh-CN');
/// await tts.speakQueue(
///   <TtsItem>[TtsItem(chapterIndex: 0, title: '第一章', text: '正文…')],
///   autoNext: true,
///   onChapterEnd: (int finishedIndex, TtsItem finished) async => null,
/// );
/// ```
///
/// 状态只有 [TtsState.idle] / [TtsState.speaking] / [TtsState.paused]。
/// 队列播完、用户 [stop]、或播放出错都会回到 idle。
///
/// ## Android 后台播放说明（本文件不改 `android/` 原生代码，需 CI/真机确认）
///
/// 1. `flutter_tts` 调用系统 `TextToSpeech` 引擎，App 进程存活时切后台一般还能继续读；
///    但部分 ROM 会在锁屏后回收进程或静音，真正可靠的后台朗读需要前台服务 + 通知。
/// 2. 若要在 `AndroidManifest.xml` 里开启后台播放，需要补：
///    ```xml
///    <queries>
///      <intent>
///        <action android:name="android.intent.action.TTS_SERVICE" />
///      </intent>
///    </queries>
///    <uses-permission android:name="android.permission.WAKE_LOCK" />
///    <uses-permission android:name="android.permission.FOREGROUND_SERVICE" />
///    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK" />
///    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" /> <!-- Android 13+ -->
///    ```
///    `queries` 是 Android 11+ 上 flutter_tts 发现系统 TTS 引擎所必需的；
///    并在 `<application>` 中声明一个带 `android:foregroundServiceType="mediaPlayback"`
///    的前台 Service（由原生插件/自写 Service 负责创建通知并持有 WakeLock）。
///    仅 `flutter_tts` 自身不创建前台服务；当前实现保证进程内/切后台可继续读，
///    锁屏长时间朗读需按上面补原生 Service 后再验证。
/// 3. `flutter_tts` 的安卓引擎没有统一的原生 pause/resume：本服务在 [pause] 时记住
///    最近一次进度回调的词边界并停止引擎，[resume] 时从该偏移续读，行为在各机型一致。
/// 4. 已注册 `setCompletionHandler` / `setErrorHandler` / `setProgressHandler`；
///    停止后 250ms 内忽略引擎迟到的完成/错误回调，避免刚切章就误判「本章读完」。
library;

import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_tts/flutter_tts.dart';

/// 听书播放状态。
enum TtsState {
  /// 空闲：没有在播放，也没有暂停中的章节。
  idle,

  /// 正在朗读。
  speaking,

  /// 已暂停，可从上次位置继续。
  paused,
}

/// 一个待朗读的段落（队列的最小单位）。
///
/// [startOffset] / [endOffset] 是该段在 [text] 里的字符区间 `[start, end)`，
/// 阅读器靠它把「正在读哪一段」映射回正文里的行区间做高亮（照开源阅读：按段落朗读、
/// 当前段文字换强调色）。
class TtsParagraph {
  const TtsParagraph({
    required this.index,
    required this.text,
    required this.startOffset,
    required this.endOffset,
  });

  /// 段落在其所在章 / 节 / 页里的序号（从 0 开始）。
  final int index;

  /// 段落纯文本（朗读用的就是它）。
  final String text;

  /// 该段在其所在章 / 节 / 页正文里的起始字符偏移（含）。
  final int startOffset;

  /// 该段在其所在章 / 节 / 页正文里的结束字符偏移（不含）。
  final int endOffset;

  int get length => endOffset - startOffset;

  @override
  String toString() =>
      'TtsParagraph($index, $startOffset..$endOffset, ${text.length}字)';
}

/// 把一段正文按「换行」切成段落（v3.4 听书的朗读粒度）。
///
/// - 空行会被跳过（不朗读空行，也不占序号）；
/// - [startOffset] / [endOffset] 是**在原文里的真实偏移**（不是去掉空行后的紧凑偏移），
///   这样高亮定位与点击回查都直接对准原文；
/// - `\r\n` / 行首尾空白只影响朗读文本（会 trim），不影响偏移区间；
/// - 纯函数，便于单测。
List<TtsParagraph> splitTtsParagraphs(String text) {
  final List<TtsParagraph> out = <TtsParagraph>[];
  if (text.isEmpty) return out;
  final List<int> bounds = <int>[0];
  for (int i = 0; i < text.length; i++) {
    if (text.codeUnitAt(i) == 10) bounds.add(i + 1);
  }
  int index = 0;
  for (int b = 0; b < bounds.length; b++) {
    final int lineStart = bounds[b];
    final int lineEnd = (b + 1 < bounds.length) ? bounds[b + 1] - 1 : text.length;
    final String raw = text.substring(lineStart, lineEnd);
    final String trimmed = raw.replaceAll('\r', '').trim();
    if (trimmed.isEmpty) continue;
    // trim 掉的首尾空白不计入区间：高亮与点击定位对准的是可见文字本身。
    final int lead = raw.length - raw.trimLeft().length;
    final int tail = raw.length - raw.trimRight().length;
    out.add(TtsParagraph(
      index: index,
      text: trimmed,
      startOffset: lineStart + lead,
      endOffset: lineEnd - tail,
    ));
    index++;
  }
  return out;
}

/// 朗读队列里的一项（通常是一章）。
class TtsItem {
  const TtsItem({
    required this.chapterIndex,
    required this.title,
    required this.text,
    this.bookTitle = '',
  });

  /// 章节序号（从 0 开始；本地 TXT 可为 0）。
  final int chapterIndex;

  /// 章节标题（展示用）。
  final String title;

  /// 要朗读的纯文本正文。
  final String text;

  /// 书名（锁屏 / 通知栏标题用「书名 · 章节名」）；空时只显示章节名。
  final String bookTitle;

  /// 通知栏标题：「书名 · 章节名」；书名为空或等于章节名时只显示章节名。
  String get notificationTitle {
    final String book = bookTitle.trim();
    final String chapter = title.trim();
    if (book.isEmpty) return chapter;
    if (chapter.isEmpty || chapter == book) return book;
    return '$book · $chapter';
  }

  @override
  String toString() => 'TtsItem($chapterIndex, $title, ${text.length}字)';
}

/// 章节读完后按需加载下一章的回调。
///
/// 仅当 `autoNext == true` 且队列里没有下一项时调用；返回非空 [TtsItem] 会追加到队列
/// 末尾并立即继续朗读（在线模式用它调 `sources.content` 取下一章）。返回 `null` 表示没有下一章。
typedef TtsChapterEndCallback = Future<TtsItem?> Function(
  int finishedChapterIndex,
  TtsItem finished,
);

/// 系统里可选的一个朗读音色（`flutter_tts.getVoices` 的一项）。
class TtsVoiceInfo {
  const TtsVoiceInfo({required this.name, required this.locale});

  /// 音色名（`setVoice` 的 `name` 参数要用它）。
  final String name;

  /// 语言区域，如 `zh-CN`。
  final String locale;

  /// 界面展示用的一行标题。
  String get display => name.isEmpty ? locale : '$name（$locale）';

  @override
  bool operator ==(Object other) =>
      other is TtsVoiceInfo && other.name == name && other.locale == locale;

  @override
  int get hashCode => Object.hash(name, locale);

  @override
  String toString() => 'TtsVoiceInfo($name, $locale)';
}

/// 朗读引擎信息（`flutter_tts.getEngines` 的一项，安卓 TTS 引擎的类名 / 包名）。
class TtsEngineInfo {
  const TtsEngineInfo({required this.name, this.packageName = ''});

  /// 引擎显示名（安卓上是引擎类名，如 `com.iflytek.xinghe...`）。
  final String name;

  /// 引擎包名；`setEngine` 需要的是包名，拿不到时回退用 [name]。
  final String packageName;

  /// 传给 `setEngine` 的值（包名优先，没有包名就用引擎名）。
  String get id => packageName.isNotEmpty ? packageName : name;

  /// 界面展示用的一行标题。
  String get display => name.isEmpty ? '系统默认' : name;
}

/// 把系统音色列表（`getVoices` 返回的 Map 列表）过滤成中文音色，并按 `name` 去重。
///
/// 抽成纯函数是为了可单测：不依赖 `flutter_tts`，输入输出都是普通 `Map`。
/// 判定「中文」：`locale` 以 `zh` 开头（含大小写 / 分隔符差异），或 `name` / `locale`
/// 文本里含中文汉字；[chineseOnly] 为 false 时全收。
List<TtsVoiceInfo> filterChineseVoices(List<dynamic> raw, {bool chineseOnly = true}) {
  final List<TtsVoiceInfo> out = <TtsVoiceInfo>[];
  if (raw.isEmpty) return out;
  final Set<String> seen = <String>{};
  for (final dynamic item in raw) {
    if (item is! Map) continue;
    final String name = '${item['name'] ?? ''}'.trim();
    final String locale = '${item['locale'] ?? ''}'.trim();
    if (name.isEmpty && locale.isEmpty) continue;
    if (chineseOnly && !_isChineseVoice(name, locale)) continue;
    if (!seen.add(name)) continue;
    out.add(TtsVoiceInfo(name: name, locale: locale));
  }
  return out;
}

bool _isChineseVoice(String name, String locale) {
  if (locale.toLowerCase().startsWith('zh')) return true;
  final String haystack = '$name $locale';
  return haystack.contains(RegExp(r'[一-鿿]'));
}

/// 听书定时关闭：到点自动 [TtsService.stop]。
///
/// 抽成独立类是为了可单测（用假的 [SleepTimer.onFire] 断言到点确实会调停止）。
class SleepTimer {
  SleepTimer({DateTime Function()? clock, this.onFire})
      : _clock = clock ?? _now;

  /// 生产环境用的时钟：当前系统时间。
  static DateTime _now() => DateTime.now();

  /// 取当前时间；测试里可以注入固定时钟。
  final DateTime Function() _clock;

  /// 到点时执行的动作（生产环境里是 `TtsService.stop`）。
  final void Function()? onFire;

  Timer? _timer;
  DateTime? _fireAt;

  /// 剩余时间；未开启或已结束时为 `null`。
  Duration? get remaining {
    final DateTime? fireAt = _fireAt;
    if (fireAt == null) return null;
    final Duration left = fireAt.difference(_clock());
    return left.isNegative ? Duration.zero : left;
  }

  /// 是否正在计时。
  bool get isRunning => _timer != null;

  /// 菜单 / 面板里显示的一行文字；未开启时为空串。
  String get text {
    final Duration? left = remaining;
    if (left == null) return '';
    // 不足一分钟时说「即将停止」，避免显示成「1 分钟后」让人误以为还有一整分钟。
    if (left < const Duration(minutes: 1)) return '即将自动停止朗读';
    // 向上取整：刚设的 30 分钟别一秒后就被显示成「29 分钟后」。
    final int totalMinutes = ((left.inMilliseconds + 59999) ~/ 60000);
    return '$totalMinutes 分钟后自动停止';
  }

  /// 开始计时；[duration] 为空或已过零时长表示取消。
  void start(Duration duration) {
    cancel();
    if (duration <= Duration.zero) return;
    _fireAt = _clock().add(duration);
    _timer = Timer(duration, () {
      _fireAt = null;
      _timer = null;
      onFire?.call();
    });
  }

  /// 取消计时（不触发停止）。
  void cancel() {
    _timer?.cancel();
    _timer = null;
    _fireAt = null;
  }
}

/// 段落读完 / 段与段之间推进的回调（高亮渲染用）。
///
/// 每前进一段就调一次；阅读器在这里把高亮移到新段（TXT / 在线改字色，
/// EPUB / PDF 调 JS `highlightParagraph`）。返回 `false` 表示调用方已不再需要朗读。
typedef TtsParagraphCallback = void Function(TtsParagraph paragraph);

/// 听书服务（单例 + [ChangeNotifier]）。
class TtsService extends ChangeNotifier {
  static const MethodChannel _notificationChannel =
      MethodChannel('dailybooks/notifications');

  /// 原生侧（安卓前台服务通知上的「上一章 / 播放暂停 / 下一章 / 停止」按钮）
  /// 回调进来的通道；方法名：`pause` / `resume` / `next` / `prev` / `stop`。
  static const MethodChannel _controlChannel = MethodChannel('dailybooks/tts_control');

  Future<void> _notify(String method, {String title = '', String text = ''}) async {
    if (!Platform.isAndroid) return;
    // 段落级进度：锁屏 / 通知栏的进度条（`PlaybackState.setProgress`）。
    final int current = _paragraphs.isEmpty ? 0 : _paragraphIndex + 1;
    final int count = _paragraphs.isEmpty ? 0 : _paragraphs.length;
    try {
      await _notificationChannel.invokeMethod<void>(method, <String, dynamic>{
        'title': title,
        'text': text,
        // 播放状态一并传给原生侧，让通知栏按钮（播放 / 暂停）显示成对的图标。
        'playing': method == 'start' ? '1' : (method == 'stop' ? '0' : '2'),
        'progress': current,
        'total': count,
      });
    } catch (_) {
      // 通知不可用时不影响朗读。
    }
  }

  /// 注册「通知栏媒体按钮」的反向通道：原生侧收到按钮点击后 invokeMethod 过来。
  Future<void> _registerControlChannel() async {
    if (!_controlChannelReady) {
      _controlChannelReady = true;
      _controlChannel.setMethodCallHandler(_handleControlCall);
    }
  }

  bool _controlChannelReady = false;

  Future<dynamic> _handleControlCall(MethodCall call) async {
    switch (call.method) {
      case 'pause':
        await pause();
      case 'resume':
        await resume();
      case 'stop':
        await stop();
      case 'next':
        await paragraphNext();
      case 'prev':
        await paragraphPrev();
    }
    return null;
  }

  TtsService._();

  /// 全局单例。
  static final TtsService instance = TtsService._();

  /// 语速倍率下限（慢一倍）。
  static const double minRate = 0.5;

  /// 语速倍率上限（快一倍）。
  static const double maxRate = 2.0;

  final FlutterTts _tts = FlutterTts();
  Future<void>? _initFuture;

  final List<TtsItem> _queue = <TtsItem>[];
  int _index = -1;
  TtsState _state = TtsState.idle;
  bool _autoNext = true;
  double _rate = 1.0;
  String _voiceId = '';
  String _voiceLocale = '';
  double _progress = 0;
  String _lastError = '';
  int _generation = 0;

  /// 当前章节被切好的段落（朗读的最小单位）。
  List<TtsParagraph> _paragraphs = const <TtsParagraph>[];

  /// 当前正在朗读（或暂停在）的段落序号（[TtsParagraph.index]）。
  int _paragraphIndex = 0;

  /// 中文音色列表缓存（首次调用 `getVoices` 后填充；失败时为空）。
  List<TtsVoiceInfo>? _voiceCache;

  /// 朗读引擎列表缓存（空表示还没问过 / 系统不可用）。
  List<TtsEngineInfo>? _engineCache;

  /// 当前选中的朗读引擎（包名，空 = 系统默认）。
  String _engine = '';

  /// 朗读引擎包名 → 显示名（`getEngines` 返回的是引擎类名，用它补全界面文案）。
  final Map<String, String> _engineLabels = <String, String>{};

  /// 定时关闭；到点自动停止朗读。
  late final SleepTimer _sleepTimer =
      SleepTimer(onFire: () => unawaited(stop()));

  /// 通知栏「上一章 / 下一章」交给阅读器实现（阅读器打开时注册，关闭时清空）。
  Future<void> Function()? _onNextChapter;
  Future<void> Function()? _onPrevChapter;

  /// 本次 `speak()` 传入的片段在整章正文里的起始偏移（暂停后续读时 > 0）。
  int _speakBase = 0;

  /// 最近一次进度回调的词首在整章正文里的偏移（暂停后从这里续读）。
  int _lastProgressStart = 0;

  /// 暂停前记住的续读偏移。
  int _resumeOffset = 0;

  /// 停引擎后的保护期：这段时间内忽略迟到的完成/错误回调。
  DateTime _suppressCompletionUntil = DateTime.fromMillisecondsSinceEpoch(0);

  TtsChapterEndCallback? _onChapterEnd;

  TtsParagraphCallback? _onParagraph;

  /// 上一段高亮的位置（供 [highlightedParagraph] 清除用）。
  TtsParagraph? _lastHighlighted;

  // ------------------------------------------------------------------ 只读状态

  TtsState get state => _state;

  bool get isSpeaking => _state == TtsState.speaking;

  bool get isPaused => _state == TtsState.paused;

  bool get isIdle => _state == TtsState.idle;

  /// 当前正在读（或暂停在）的章节；空闲时为 `null`。
  TtsItem? get current =>
      (_index >= 0 && _index < _queue.length) ? _queue[_index] : null;

  /// 当前章节序号；空闲时为 `null`。
  int? get currentChapterIndex => current?.chapterIndex;

  /// 当前章节标题；空闲时为空串。
  String get currentTitle => current?.title ?? '';

  /// 锁屏 / 通知栏标题：「书名 · 章节名」；空闲时为空串。
  String get notificationTitle => current?.notificationTitle ?? '';

  /// 当前章节进度 0.0–1.0。
  double get progress => _progress;

  /// 当前正在朗读（或暂停在）的段落；空闲或还没切段时为 `null`。
  ///
  /// 阅读器靠它决定正文里哪几行换强调色（[TtsParagraph.startOffset] /
  /// [TtsParagraph.endOffset] 是该段在正文里的字符区间）。
  TtsParagraph? get currentParagraph {
    final int idx = _paragraphs.isEmpty ? -1 : _paragraphIndex;
    if (idx < 0 || idx >= _paragraphs.length) return null;
    return _paragraphs[idx];
  }

  /// 当前段在其所在章 / 节 / 页内的序号（从 0 开始）；空闲时为 `null`。
  int? get currentParagraphIndex => currentParagraph?.index;

  /// 段落级进度 0.0–1.0（当前段在整章段落中的位置；只有一段时为 0）。
  double get paragraphProgress {
    if (_paragraphs.isEmpty) return 0;
    if (_paragraphs.length == 1) return 1;
    return _paragraphIndex / (_paragraphs.length - 1);
  }

  /// 当前章节（正在朗读或暂停在的那一项）；空闲时为 `null`。
  TtsItem? get currentChapter => current;

  /// 当前章的段落总数（朗读中为 0 表示还没切段）。
  int get paragraphCount => _paragraphs.length;

  /// 语速倍率（0.5–2.0，1.0 为正常）。
  double get rate => _rate;

  bool get autoNext => _autoNext;

  String get voice => _voiceId;

  /// 所选音色的语言区域（如 `zh-CN`）。
  String get voiceLocale => _voiceLocale;

  /// 当前朗读引擎（包名，空串表示系统默认）。
  String get engine => _engine;

  /// 定时关闭剩余时间；未开启时为空。
  Duration? get sleepRemaining => _sleepTimer.remaining;

  /// 定时关闭在界面上显示的一行文字；未开启时为空串。
  String get sleepTimerText => _sleepTimer.text;

  /// 定时关闭是否正在计时。
  bool get sleepTimerRunning => _sleepTimer.isRunning;

  /// 最近一次错误说明（中文）；正常为空串。
  String get lastError => _lastError;

  // ------------------------------------------------------------------ 对外方法

  /// 朗读队列。
  ///
  /// - [items]：按顺序朗读的章节；空文本会被自动过滤。每项内部再按换行切成段落，
  ///   一段一段地读（v3.4 的朗读粒度）。
  /// - [paragraphs]：显式指定当前项的段落（不传就按 [splitTtsParagraphs] 自动切）。
  ///   阅读器用它传「点正文某段从该段开始」的起点。
  /// - [startParagraph]：从第几段开始（按 [TtsParagraph.index] 匹配，找不到就从头）。
  /// - [autoNext]：为 true 时读完当前项自动读队列下一项；队列读完后再看 [onChapterEnd]。
  /// - [onChapterEnd]：仅 `autoNext == true` 且队列没有下一项时调用；返回非空项则继续，
  ///   返回 null 则结束。在线模式可在回调里按 `chapterIndex + 1` 取下一章正文。
  /// - [onParagraph]：每朗读一段调一次（高亮渲染用）。
  ///
  /// 会先停止当前正在播放的内容，再从 [items] 第一项开始。
  Future<void> speakQueue(
    List<TtsItem> items, {
    bool autoNext = true,
    List<TtsParagraph>? paragraphs,
    int startParagraph = 0,
    TtsChapterEndCallback? onChapterEnd,
    TtsParagraphCallback? onParagraph,
  }) async {
    final List<TtsItem> playable = items
        .where((TtsItem item) => item.text.trim().isNotEmpty)
        .toList(growable: false);

    _generation++;
    final int gen = _generation;
    _state = TtsState.idle;
    _queue
      ..clear()
      ..addAll(playable);
    _index = playable.isEmpty ? -1 : 0;
    _autoNext = autoNext;
    _onChapterEnd = onChapterEnd;
    _onParagraph = onParagraph;
    _lastHighlighted = null;
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _lastError = '';
    if (paragraphs != null) {
      _paragraphs = paragraphs;
      _paragraphIndex = _findParagraphIndex(paragraphs, startParagraph);
    } else {
      _paragraphs = const <TtsParagraph>[];
      _paragraphIndex = 0;
    }
    notifyListeners();

    await _stopEngine();
    if (gen != _generation) return;
    if (_index < 0) return;
    await _ensureInitialised();
    if (gen != _generation) return;
    await _speakCurrent();
  }

  /// 从某一段开始朗读（[speakQueue] 的 [startParagraph] 之外的便捷入口）。
  ///
  /// 用于「点正文任意段，从该段开始并继续整章」：段落已在队列里，这里只挪起点。
  /// 当前没有段落（还没开始朗读）时返回 false，调用方应先 [speakQueue]。
  bool startFromParagraph(int paragraphIndex) {
    final TtsParagraph? target = _paragraphs
        .where((TtsParagraph p) => p.index == paragraphIndex)
        .cast<TtsParagraph?>()
        .firstWhere((TtsParagraph? p) => p != null, orElse: () => null);
    if (target == null) return false;
    return jumpToParagraphIndex(target.index);
  }

  /// 跳到第 [index] 段并立即续读（播放中的从新段重读，暂停中的直接续读）。
  ///
  /// 段序越界会被夹紧到 `[0, paragraphCount)`。
  bool jumpToParagraphIndex(int index) {
    if (_paragraphs.isEmpty) return false;
    final int safe = _clampInt(index, 0, _paragraphs.length - 1);
    _paragraphIndex = safe;
    _progress = 0;
    _resumeOffset = 0;
    _generation++;
    if (_state == TtsState.speaking) {
      unawaited(_speakCurrent());
    } else if (_state == TtsState.paused) {
      unawaited(_speakCurrent());
    }
    return true;
  }

  /// 上一段（段落级）。已到第一段时回到上一项（章 / 节 / 页）的末尾段。
  ///
  /// 返回是否真的动了；没动（例如空闲、或已在最开头）时返回 false。
  Future<bool> paragraphPrev() async {
    if (_state == TtsState.idle) return false;
    if (_paragraphIndex > 0) {
      _paragraphIndex--;
      // 段内挪动必须重发朗读：否则引擎还在念上一段，等它读完 _handleComplete 又会再 +1。
      _resumeOffset = 0;
      _progress = 0;
      _generation++;
      _notifyParagraph();
      if (_state == TtsState.speaking || _state == TtsState.paused) {
        await _stopEngine();
        await _speakCurrent();
      }
      return true;
    }
    final TtsItem? previous = (_index > 0) ? _queue[_index - 1] : null;
    if (previous == null) return false;
    _index--;
    _resumeOffset = 0;
    _progress = 0;
    await _loadParagraphs(previous);
    if (_paragraphs.isNotEmpty) _paragraphIndex = _paragraphs.length - 1;
    if (_state == TtsState.speaking || _state == TtsState.paused) {
      await _speakCurrent();
    }
    return true;
  }

  /// 下一段（段落级）。已到本项最后一段时推进到下一项（章 / 节 / 页）。
  ///
  /// 返回是否真的动了。
  Future<bool> paragraphNext() async {
    if (_state == TtsState.idle) return false;
    if (_paragraphIndex + 1 < _paragraphs.length) {
      _paragraphIndex++;
      _resumeOffset = 0;
      _progress = 0;
      _generation++;
      _notifyParagraph();
      if (_state == TtsState.speaking || _state == TtsState.paused) {
        await _stopEngine();
        await _speakCurrent();
      }
      return true;
    }
    if (_index + 1 < _queue.length) {
      _index++;
      _resumeOffset = 0;
      _progress = 0;
      final TtsItem? next = current;
      if (next == null) return false;
      await _loadParagraphs(next);
      _paragraphIndex = 0;
      if (_state == TtsState.speaking || _state == TtsState.paused) {
        await _speakCurrent();
      }
      return true;
    }
    // 队列里没有了：交给「下一章」回调（在线书 / EPUB 下一节 / PDF 下一页）。
    final TtsChapterEndCallback? loader = _onChapterEnd;
    if (loader != null) {
      final TtsItem? next = await loader(current?.chapterIndex ?? -1, current!);
      if (next != null && next.text.trim().isNotEmpty) {
        _queue.add(next);
        _index = _queue.length - 1;
        _resumeOffset = 0;
        _progress = 0;
        await _loadParagraphs(next);
        _paragraphIndex = 0;
        if (_state == TtsState.speaking || _state == TtsState.paused) {
          await _speakCurrent();
        }
        return true;
      }
    }
    return false;
  }

  /// 当前高亮中的段落（阅读器渲染时取一次即可；[currentParagraph] 是语义上的「正在读哪段」）。
  ///
  /// 暂停 / 停止 / 手动翻页时变回 `null` —— 阅读器看到 `null` 就清掉强调色（照开源阅读行为）。
  TtsParagraph? get highlightedParagraph => _lastHighlighted;

  /// 清掉高亮（暂停 / 停止 / 手动翻页时由阅读器调用，确保不残留）。
  void clearHighlight() {
    if (_lastHighlighted == null) return;
    _lastHighlighted = null;
    notifyListeners();
  }

  /// 暂停：记住当前词边界并停止引擎。
  ///
  /// 暂停会清掉正文高亮（照开源阅读行为：暂停 / 停止 / 手动翻页都不留高亮）。
  Future<void> pause() async {
    if (_state != TtsState.speaking) return;
    _resumeOffset = _lastProgressStart;
    _generation++;
    _state = TtsState.paused;
    _lastHighlighted = null;
    notifyListeners();
    await _stopEngine();
    final TtsItem? item = current;
    if (item != null) {
      await _notify('update', title: item.notificationTitle, text: '已暂停');
    }
  }

  /// 继续：从当前段落接着读（引擎不支持暂停时「继续 = 从当前段重读」）。
  Future<void> resume() async {
    if (_state != TtsState.paused || current == null) return;
    _resumeOffset = _lastProgressStart;
    await _speakCurrent();
  }

  /// 停止并清空队列，回到 idle（同时清掉正文高亮）。
  Future<void> stop() async {
    await _notify('stop');
    _sleepTimer.cancel();
    _generation++;
    final bool changed = _state != TtsState.idle || _queue.isNotEmpty;
    _state = TtsState.idle;
    _queue.clear();
    _index = -1;
    _paragraphs = const <TtsParagraph>[];
    _paragraphIndex = 0;
    _lastHighlighted = null;
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _onChapterEnd = null;
    _onParagraph = null;
    if (changed) notifyListeners();
    await _stopEngine();
  }

  /// 设置语速倍率（0.5–2.0，超出自动夹紧）。内部换算为 flutter_tts 的 0–1 速率。
  Future<void> setRate(double multiplier) async {
    final double clamped = multiplier < minRate
        ? minRate
        : (multiplier > maxRate ? maxRate : multiplier);
    if ((clamped - _rate).abs() < 0.005) return;
    _rate = clamped;
    notifyListeners();
    if (_initFuture != null) {
      try {
        await _tts.setSpeechRate(_engineRate(_rate));
      } catch (_) {
        // 引擎设置失败不阻断朗读，使用其默认语速。
      }
    }
  }

  /// 设置自动下一章开关。朗读中关闭会在当前章读完后停在 idle。
  void setAutoNext(bool value) {
    if (_autoNext == value) return;
    _autoNext = value;
    notifyListeners();
  }

  /// 设置音色。
  ///
  /// [voiceId] 为系统 TTS 返回的音色名（`getVoices()` 里的 `name`）；[locale] 如 `zh-CN`。
  /// 某些安卓引擎不支持按名字选音色，失败时静默回退到系统默认音色（[lastError] 不报错）。
  Future<void> setVoice(String voiceId, {String locale = ''}) async {
    _voiceId = voiceId.trim();
    _voiceLocale = locale.trim();
    notifyListeners();
    if (_initFuture != null) {
      await _applyVoice();
    }
  }

  /// 取本机可选的朗读音色（默认只留中文音色，按 `name` 去重）。
  ///
  /// 结果会缓存；[refresh] 传 true 强制重新查询一次（例如刚装完语音包）。
  /// 查询失败（引擎未就绪等）返回空列表，不抛异常。
  Future<List<TtsVoiceInfo>> availableVoices({
    bool chineseOnly = true,
    bool refresh = false,
  }) async {
    if (!refresh) {
      final List<TtsVoiceInfo>? cached = _voiceCache;
      if (cached != null) return cached;
    }
    List<dynamic> raw = <dynamic>[];
    try {
      final dynamic result = await _tts.getVoices;
      if (result is List) raw = result;
    } catch (_) {
      // 引擎未就绪 / 系统不支持列出音色时返回空。
    }
    final List<TtsVoiceInfo> voices = filterChineseVoices(raw, chineseOnly: chineseOnly);
    if (!chineseOnly) {
      _voiceCache = voices;
    } else {
      // 中文子集也缓存（同一个 FlutterTts 实例的音色不会变），
      // 但只有第一次成功拿到列表时才写缓存，失败时空列表不落缓存。
      if (raw.isNotEmpty || _voiceCache == null) {
        _voiceCache = voices;
      }
    }
    return voices;
  }

  /// 按音色名 + 语言区域选中音色；成功返回 true，失败（引擎不支持）静默返回 false。
  Future<bool> setVoiceById(String name, String locale) async {
    final String trimmedName = name.trim();
    if (trimmedName.isEmpty) return false;
    _voiceId = trimmedName;
    _voiceLocale = locale.trim();
    notifyListeners();
    try {
      await _applyVoice();
      return true;
    } catch (_) {
      return false;
    }
  }

  /// 取本机已安装的朗读引擎列表（安卓；失败静默返回空）。
  Future<List<TtsEngineInfo>> availableEngines() async {
    final List<TtsEngineInfo>? cached = _engineCache;
    if (cached != null) return cached;
    final List<TtsEngineInfo> engines = <TtsEngineInfo>[
      const TtsEngineInfo(name: '', packageName: ''),
    ];
    try {
      final dynamic result = await _tts.getEngines;
      if (result is List) {
        for (final dynamic item in result) {
          final String name = '${item ?? ''}'.trim();
          if (name.isEmpty) continue;
          _engineLabels[name] = name;
          engines.add(TtsEngineInfo(name: name, packageName: name));
        }
      }
    } catch (_) {
      // 非安卓平台 / 引擎未就绪：只保留「系统默认」这一项。
    }
    _engineCache = engines;
    return engines;
  }

  /// 切换朗读引擎（传包名；空串 = 系统默认）。成功返回 true。
  Future<bool> setEngine(String packageName) async {
    final String trimmed = packageName.trim();
    try {
      if (trimmed.isNotEmpty) {
        await _tts.setEngine(trimmed);
      }
      _engine = trimmed;
      notifyListeners();
      return true;
    } catch (_) {
      return false;
    }
  }

  // ----------------------------------------------------------- 定时关闭

  /// 开启定时关闭：[duration] 为空或已过去时等同于关闭定时。
  void startSleepTimer(Duration duration) {
    _sleepTimer.start(duration);
    notifyListeners();
  }

  /// 关闭定时。
  void cancelSleepTimer() {
    _sleepTimer.cancel();
    notifyListeners();
  }

  // ----------------------------------------------------------- 上一章 / 下一章

  /// 注册「上一章 / 下一章」回调（由阅读器实现）。
  ///
  /// 通知栏的媒体按钮（以及未来的蓝牙耳机硬件键）会调到这里；
  /// 阅读器打开时注册、关闭时传 `null` 清空。
  void setChapterHandlers({
    Future<void> Function()? onNext,
    Future<void> Function()? onPrev,
  }) {
    _onNextChapter = onNext;
    _onPrevChapter = onPrev;
  }

  /// 通知栏「上一章」：交给注册过的阅读器回调；没有回调时返回 false。
  Future<bool> chapterPrev() async {
    final Future<void> Function()? handler = _onPrevChapter;
    if (handler == null) return false;
    try {
      await handler();
      return true;
    } catch (_) {
      return false;
    }
  }

  /// 通知栏「下一章」。
  Future<bool> chapterNext() async {
    final Future<void> Function()? handler = _onNextChapter;
    if (handler == null) return false;
    try {
      await handler();
      return true;
    } catch (_) {
      return false;
    }
  }

  // ------------------------------------------------------------------ 内部实现

  double _engineRate(double multiplier) {
    // flutter_tts 的 0.5 约等于正常语速；倍率 1.0 -> 0.5，2.0 -> 1.0。
    final double converted = multiplier * 0.5;
    if (converted < 0.1) return 0.1;
    if (converted > 1.0) return 1.0;
    return converted;
  }

  Future<void> _ensureInitialised() {
    return _initFuture ??= _doInitialise();
  }

  Future<void> _doInitialise() async {
    _tts.setCompletionHandler(_handleComplete);
    _tts.setErrorHandler(_handleError);
    _tts.setProgressHandler(_handleProgress);
    _registerControlChannel();
    if (_engine.isNotEmpty) {
      try {
        await _tts.setEngine(_engine);
      } catch (_) {}
    }
    try {
      await _tts.setLanguage('zh-CN');
    } catch (_) {
      // 系统没有中文语音包时保持默认语言，正文朗读仍会尝试。
    }
    try {
      await _tts.setPitch(1.0);
    } catch (_) {}
    try {
      await _tts.setVolume(1.0);
    } catch (_) {}
    try {
      await _tts.setSpeechRate(_engineRate(_rate));
    } catch (_) {}
    if (_voiceId.isNotEmpty || _voiceLocale.isNotEmpty) {
      await _applyVoice();
    }
  }

  Future<void> _applyVoice() async {
    try {
      String locale = _voiceLocale;
      if (_voiceId.isNotEmpty && locale.isEmpty) {
        // 安卓按 name + locale 精确匹配音色；只给了 voiceId 时先从系统列表里找 locale。
        final dynamic raw = await _tts.getVoices;
        if (raw is List) {
          for (final dynamic item in raw) {
            if (item is Map && '${item['name'] ?? ''}' == _voiceId) {
              locale = '${item['locale'] ?? ''}';
              break;
            }
          }
        }
      }
      if (locale.isNotEmpty) {
        await _tts.setLanguage(locale);
      }
      if (_voiceId.isNotEmpty) {
        await _tts.setVoice(<String, String>{
          'name': _voiceId,
          if (locale.isNotEmpty) 'locale': locale,
        });
      }
    } catch (_) {
      // 部分安卓引擎不支持按名字选音色，忽略并使用系统默认。
    }
  }

  Future<void> _stopEngine() async {
    _suppressCompletionUntil = DateTime.now().add(const Duration(milliseconds: 250));
    try {
      await _tts.stop();
    } catch (_) {
      // 引擎未初始化/已停止时 stop 可能抛异常，忽略。
    }
  }

  Future<void> _speakCurrent() async {
    final TtsItem? item = current;
    if (item == null) {
      _finish();
      return;
    }
    final int gen = _generation;
    // 本项的段落还没切过（例如 `jumpToItem` 刚换项）就先切一遍。
    if (_paragraphs.isEmpty) await _loadParagraphs(item);
    if (gen != _generation) return;

    final TtsParagraph? paragraph = currentParagraph;
    if (paragraph == null) {
      // 取不到段落（空文本）：当作本项读完，交给队列 / 下一章回调。
      _progress = 1.0;
      _advanceFromCompletion();
      return;
    }

    final String full = item.text;
    final int maxStart = full.isEmpty ? 0 : full.length - 1;
    final int start = _clampInt(_resumeOffset, 0, maxStart);
    // 段落文本就是朗读单元；从段落起点开始读，读到段落结尾。
    final int paraStart = _clampInt(paragraph.startOffset, 0, maxStart);
    // 续读（暂停后继续 / 引擎不支持暂停时「从当前段重读」）：如果记住的偏移落在这段里，
    // 就从那个位置接着读；否则读整段。
    final int chunkStart = start >= paraStart && start < paragraph.endOffset
        ? start
        : paraStart;
    final String chunk = full.substring(chunkStart, paragraph.endOffset);

    _speakBase = start;
    _lastProgressStart = start;
    _state = TtsState.speaking;
    _lastError = '';
    _progress = full.isEmpty ? 0.0 : (paragraph.startOffset / full.length);
    notifyListeners();
    _highlight(paragraph);
    _notify('start', title: item.notificationTitle, text: _preview(paragraph.text));

    try {
      await _ensureInitialised();
      if (gen != _generation) return;
      dynamic result = await _tts.speak(chunk);
      if (gen != _generation || _state != TtsState.speaking) return;
      if (result == false || result == 0) {
        // 安卓首次调用时系统 TTS 引擎可能还在初始化（插件会返回 false 并重新建引擎），稍等重试一次。
        await Future<void>.delayed(const Duration(milliseconds: 500));
        if (gen != _generation || _state != TtsState.speaking) return;
        result = await _tts.speak(chunk);
        if (gen != _generation || _state != TtsState.speaking) return;
        if (result == false || result == 0) {
          _lastError = '朗读启动失败：系统 TTS 引擎未就绪（请检查系统“文字转语音”设置）';
          _state = TtsState.idle;
          notifyListeners();
        }
      }
    } catch (error) {
      if (gen != _generation) return;
      _lastError = '朗读启动失败：$error';
      _state = TtsState.idle;
      notifyListeners();
    }
  }

  /// 把一段文本的预览文字取出来（通知栏第二行 / 播放面板都用，最多 [limit] 字）。
  String _preview(String text, {int limit = 20}) {
    final String trimmed = text.replaceAll(RegExp(r'\s+'), ' ').trim();
    if (trimmed.length <= limit) return trimmed;
    return '${trimmed.substring(0, limit)}…';
  }

  /// 高亮当前段：记住它（供 [highlightedParagraph] 读取），并通知阅读器重绘。
  void _highlight(TtsParagraph paragraph) {
    if (_lastHighlighted == paragraph) return;
    _lastHighlighted = paragraph;
    _onParagraph?.call(paragraph);
    notifyListeners();
  }

  /// 段落变化后通知一次（上一段 / 下一段手动切换时高亮要跟着走）。
  void _notifyParagraph() {
    _highlight(currentParagraph!);
  }

  /// 把某一项（章 / 节 / 页）的正文切成段落。
  Future<void> _loadParagraphs(TtsItem item) async {
    if (_paragraphs.isNotEmpty) return;
    _paragraphs = splitTtsParagraphs(item.text);
    if (_paragraphIndex >= _paragraphs.length) _paragraphIndex = 0;
  }

  void _handleComplete() {
    if (_state != TtsState.speaking) return;
    if (DateTime.now().isBefore(_suppressCompletionUntil)) return;
    final TtsItem? finished = current;
    if (finished == null) return;
    // 本段读完：先看还有没有下一段（整章 / 整节 / 整页逐段读），
    // 没有下一段才算「本项读完」，交给队列 / 下一章回调。
    if (_paragraphIndex + 1 < _paragraphs.length) {
      _paragraphIndex++;
      _highlight(currentParagraph!);
      unawaited(_speakCurrent());
      return;
    }
    if (_progress < 1.0) {
      _progress = 1.0;
      notifyListeners();
    }
    _advanceFromCompletion();
  }

  void _handleError(dynamic message) {
    if (_state != TtsState.speaking) return;
    if (DateTime.now().isBefore(_suppressCompletionUntil)) return;
    _lastError = '朗读出错：$message';
    _state = TtsState.idle;
    notifyListeners();
  }

  void _handleProgress(String text, int startOffset, int endOffset, String word) {
    if (_state != TtsState.speaking) return;
    final TtsItem? item = current;
    if (item == null) return;
    final int total = item.text.length;
    if (total <= 0) return;
    final int globalStart = _clampInt(_speakBase + startOffset, 0, total);
    final int globalEnd = _clampInt(_speakBase + endOffset, 0, total);
    _lastProgressStart = globalStart;
    // 进度按「段落序号 + 段内位置」算，跨段时不会因为段长差异来回跳。
    final double next = _chapterProgress(globalEnd);
    if ((next - _progress).abs() >= 0.01 || next >= 1.0) {
      _progress = next;
      notifyListeners();
    }
  }

  /// 把正文里的字符偏移换算成本项的 0.0–1.0 进度（段落序号 + 段内比例）。
  double _chapterProgress(int offset) {
    if (_paragraphs.isEmpty) return 0.0;
    final int total = current?.text.length ?? 0;
    if (total <= 0) return 0.0;
    int index = _paragraphIndex;
    for (int i = 0; i < _paragraphs.length; i++) {
      if (_paragraphs[i].startOffset <= offset) {
        index = i;
      } else {
        break;
      }
    }
    if (_paragraphs.length == 1) return offset / total;
    final TtsParagraph paragraph = _paragraphs[index];
    final int span = paragraph.length <= 0 ? 1 : paragraph.length;
    final double within =
        ((offset - paragraph.startOffset).clamp(0, span)) / span;
    return (index + within) / _paragraphs.length;
  }

  Future<void> _advanceFromCompletion() async {
    final int gen = _generation;
    final TtsItem? finished = current;
    if (finished == null) {
      _finish();
      return;
    }
    if (!_autoNext) {
      _finish();
      return;
    }
    if (_index + 1 < _queue.length) {
      await jumpToItem(_index + 1);
      if (current != null) await _speakCurrent();
      return;
    }
    final TtsChapterEndCallback? loader = _onChapterEnd;
    if (loader != null) {
      TtsItem? next;
      try {
        next = await loader(finished.chapterIndex, finished);
      } catch (error) {
        if (gen != _generation) return;
        _lastError = '加载下一章失败：$error';
        _finish();
        return;
      }
      if (gen != _generation) return;
      if (_state != TtsState.speaking) return;
      if (!_autoNext) {
        _finish();
        return;
      }
      if (next != null && next.text.trim().isNotEmpty) {
        _queue.add(next);
        _index = _queue.length - 1;
        _paragraphs = const <TtsParagraph>[];
        _paragraphIndex = 0;
        _resumeOffset = 0;
        _progress = 0;
        await _speakCurrent();
        return;
      }
    }
    _finish();
  }

  void _finish() {
    _generation++;
    _state = TtsState.idle;
    _queue.clear();
    _index = -1;
    _paragraphs = const <TtsParagraph>[];
    _paragraphIndex = 0;
    _lastHighlighted = null;
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _onChapterEnd = null;
    _onParagraph = null;
    notifyListeners();
  }

  /// 找到段序为 [paragraphIndex] 的段落在列表中的下标；找不到时退回首段下标。
  int _findParagraphIndex(List<TtsParagraph> paragraphs, int paragraphIndex) {
    if (paragraphs.isEmpty) return 0;
    for (int i = 0; i < paragraphs.length; i++) {
      if (paragraphs[i].index == paragraphIndex) return i;
    }
    return 0;
  }

  /// 切换当前项（章 / 节 / 页）时调用：重新切段并从头读。
  ///
  /// 上一段 / 下一段跨项时用它。
  Future<void> jumpToItem(int itemIndex) async {
    if (_queue.isEmpty) return;
    final int safe = _clampInt(itemIndex, 0, _queue.length - 1);
    if (safe == _index) return;
    _index = safe;
    _paragraphs = const <TtsParagraph>[];
    _paragraphIndex = 0;
    _resumeOffset = 0;
    _progress = 0;
    _generation++;
    if (_state == TtsState.speaking || _state == TtsState.paused) {
      await _speakCurrent();
    }
  }

  int _clampInt(int value, int min, int max) {
    if (value < min) return min;
    if (value > max) return max;
    return value;
  }
}
