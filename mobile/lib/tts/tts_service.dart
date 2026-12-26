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

/// 朗读队列里的一项（通常是一章）。
class TtsItem {
  const TtsItem({
    required this.chapterIndex,
    required this.title,
    required this.text,
  });

  /// 章节序号（从 0 开始；本地 TXT 可为 0）。
  final int chapterIndex;

  /// 章节标题（展示用）。
  final String title;

  /// 要朗读的纯文本正文。
  final String text;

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

/// 听书服务（单例 + [ChangeNotifier]）。
class TtsService extends ChangeNotifier {
  static const MethodChannel _notificationChannel =
      MethodChannel('dailybooks/notifications');

  Future<void> _notify(String method, {String title = '', String text = ''}) async {
    if (!Platform.isAndroid) return;
    try {
      await _notificationChannel.invokeMethod<void>(method, <String, String>{
        'title': title,
        'text': text,
      });
    } catch (_) {
      // 通知不可用时不影响朗读。
    }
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

  /// 本次 `speak()` 传入的片段在整章正文里的起始偏移（暂停后续读时 > 0）。
  int _speakBase = 0;

  /// 最近一次进度回调的词首在整章正文里的偏移（暂停后从这里续读）。
  int _lastProgressStart = 0;

  /// 暂停前记住的续读偏移。
  int _resumeOffset = 0;

  /// 停引擎后的保护期：这段时间内忽略迟到的完成/错误回调。
  DateTime _suppressCompletionUntil = DateTime.fromMillisecondsSinceEpoch(0);

  TtsChapterEndCallback? _onChapterEnd;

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

  /// 当前章节进度 0.0–1.0。
  double get progress => _progress;

  /// 语速倍率（0.5–2.0，1.0 为正常）。
  double get rate => _rate;

  bool get autoNext => _autoNext;

  String get voice => _voiceId;

  /// 最近一次错误说明（中文）；正常为空串。
  String get lastError => _lastError;

  // ------------------------------------------------------------------ 对外方法

  /// 朗读队列。
  ///
  /// - [items]：按顺序朗读的章节；空文本会被自动过滤。
  /// - [autoNext]：为 true 时读完当前项自动读队列下一项；队列读完后再看 [onChapterEnd]。
  /// - [onChapterEnd]：仅 `autoNext == true` 且队列没有下一项时调用；返回非空项则继续，
  ///   返回 null 则结束。在线模式可在回调里按 `chapterIndex + 1` 取下一章正文。
  ///
  /// 会先停止当前正在播放的内容，再从 [items] 第一项开始。
  Future<void> speakQueue(
    List<TtsItem> items, {
    bool autoNext = true,
    TtsChapterEndCallback? onChapterEnd,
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
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _lastError = '';
    notifyListeners();

    await _stopEngine();
    if (gen != _generation) return;
    if (_index < 0) return;
    await _ensureInitialised();
    if (gen != _generation) return;
    await _speakCurrent();
  }

  /// 暂停：记住当前词边界并停止引擎。
  Future<void> pause() async {
    if (_state != TtsState.speaking) return;
    _resumeOffset = _lastProgressStart;
    _generation++;
    _state = TtsState.paused;
    notifyListeners();
    await _stopEngine();
    final TtsItem? item = current;
    if (item != null) {
      await _notify('update', title: item.title, text: '已暂停');
    }
  }

  /// 继续：从暂停位置（上次词边界）接着读当前章节。
  Future<void> resume() async {
    if (_state != TtsState.paused || current == null) return;
    _resumeOffset = _lastProgressStart;
    await _speakCurrent();
  }

  /// 停止并清空队列，回到 idle。
  Future<void> stop() async {
    await _notify('stop');
    _generation++;
    final bool changed = _state != TtsState.idle || _queue.isNotEmpty;
    _state = TtsState.idle;
    _queue.clear();
    _index = -1;
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _onChapterEnd = null;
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
    final String full = item.text;
    final int maxStart = full.isEmpty ? 0 : full.length - 1;
    final int start = _clampInt(_resumeOffset, 0, maxStart);
    final String chunk = full.substring(start);

    _speakBase = start;
    _lastProgressStart = start;
    _state = TtsState.speaking;
    _lastError = '';
    _progress = full.isEmpty ? 0.0 : start / full.length;
    notifyListeners();
    _notify('start', title: item.title, text: '正在朗读');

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

  void _handleComplete() {
    if (_state != TtsState.speaking) return;
    if (DateTime.now().isBefore(_suppressCompletionUntil)) return;
    final TtsItem? finished = current;
    if (finished == null) return;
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
    final double next = globalEnd / total;
    if ((next - _progress).abs() >= 0.01 || next >= 1.0) {
      _progress = next;
      notifyListeners();
    }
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
      _index += 1;
      _resumeOffset = 0;
      _progress = 0;
      await _speakCurrent();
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
    _resumeOffset = 0;
    _speakBase = 0;
    _lastProgressStart = 0;
    _progress = 0;
    _onChapterEnd = null;
    notifyListeners();
  }

  int _clampInt(int value, int min, int max) {
    if (value < min) return min;
    if (value > max) return max;
    return value;
  }
}
