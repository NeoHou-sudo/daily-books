import 'dart:async';

import '../rust/native_bridge.dart';
import 'download_notification.dart';

/// 后台下载任务的一次轮询结果。
///
/// [state] 取 `running` / `done` / `failed`（以及超时 `timeout`、取消 `cancelled`）；
/// `done` 只代表任务跑完，是否成功要看 `results[i].ok`。
class DownloadPoll {
  const DownloadPoll({
    required this.state,
    this.ok = false,
    this.result,
    this.error,
    this.okCount = 0,
    this.quotaRemaining,
    this.progress = 0,
    this.done = 0,
    this.total = 0,
  });

  final String state;
  final bool ok;

  /// 下载成功时的单本结果（`file` / `ext` / `size` / `ok` …）。
  final Map<String, dynamic>? result;

  /// 失败原因（中文）。
  final String? error;

  /// 这次任务成功了几本（`ok_count`）。
  final int okCount;

  /// 下载后还剩多少额度（引擎没给时为 null）。
  final int? quotaRemaining;

  /// 任务进度（0–1）。
  final num progress;

  /// 已完成 / 总数（进度用 `done / total`，`current` 在运行中可能为空）。
  final int done;
  final int total;
}

/// 多本下载任务的一次轮询快照（Z-Library 页进度行 / 结果卡片用）。
class DownloadJobStatus {
  const DownloadJobStatus({
    required this.state,
    this.results = const <Map<String, dynamic>>[],
    this.current = '',
    this.okCount = 0,
    this.quotaRemaining,
    this.progress = 0,
    this.done = 0,
    this.total = 0,
    this.error,
    this.note = '',
    this.queued = false,
    this.position = 0,
  });

  factory DownloadJobStatus.fromJson(Map<String, dynamic> json) {
    final Object? raw = json['results'];
    final List<Map<String, dynamic>> results = raw is List
        ? raw
            .whereType<Map>()
            .map((Map e) => Map<String, dynamic>.from(e))
            .toList()
        : <Map<String, dynamic>>[];
    final Object? remaining = json['quota_remaining'];
    final String error = '${json['error'] ?? ''}'.trim();
    final String note = '${json['note'] ?? ''}'.trim();
    // v3.11 AC3：排队状态由 `state == "queued"` 决定（排队时为第几位）。
    final String state = '${json['state'] ?? ''}';
    return DownloadJobStatus(
      state: state,
      results: results,
      current: '${json['current'] ?? ''}'.trim(),
      okCount: _intOf(json['ok_count']),
      quotaRemaining: remaining is num ? remaining.toInt() : null,
      progress: json['progress'] is num ? json['progress'] as num : 0,
      done: _intOf(json['done']),
      total: _intOf(json['total']),
      error: error.isEmpty ? null : error,
      note: note,
      queued: state == 'queued',
      position: _intOf(json['position']),
    );
  }

  final String state;
  final List<Map<String, dynamic>> results;

  /// 正在下载的那本（运行中可能为空）。
  final String current;
  final int okCount;
  final int? quotaRemaining;
  final num progress;
  final int done;
  final int total;
  final String? error;

  /// 引擎给的当前步骤说明（例如「正在换入口重试…」）；为空时用默认文案。
  final String note;

  /// v3.11 AC3：这个任务还在排队（没轮到下载）。
  final bool queued;

  /// v3.11 AC3：排队中的位置（从 1 起）；非排队为 0。
  final int position;

  /// 任务已跑完（全部成功 / 部分成功 / 全失败都算）。
  bool get finished => state == 'done' || state == 'failed' || state == 'error';

  /// v3.11 AC3：排队中的进度文案；非排队为空串。
  String get progressText => queued ? '排队中（第 $position 位）' : '';
}

/// v3.11 AC3：`download.queue` 里的一条任务（运行中 / 排队中 / 最近结束共用）。
class QueueJob {
  const QueueJob({
    required this.jobId,
    this.titles = const <String>[],
    this.authors = const <String>[],
    this.state = '',
    this.position = 0,
    this.done = 0,
    this.total = 0,
    this.okCount = 0,
    this.progress = 0,
    this.error = '',
    this.createdAt = 0,
  });

  factory QueueJob.fromJson(Map<String, dynamic> json) {
    final Object? rawTitles = json['titles'];
    final List<String> titles = rawTitles is List
        ? rawTitles
            .whereType<String>()
            .map((String s) => s.trim())
            .where((String s) => s.isNotEmpty)
            .toList()
        : <String>[];
    final Object? rawAuthors = json['authors'];
    final List<String> authors = rawAuthors is List
        ? rawAuthors
            .whereType<String>()
            .map((String s) => s.trim())
            .toList()
        : <String>[];
    return QueueJob(
      jobId: '${json['job_id'] ?? ''}',
      titles: titles,
      authors: authors,
      state: '${json['state'] ?? ''}',
      position: _intOf(json['position']),
      done: _intOf(json['done']),
      total: _intOf(json['total']),
      okCount: _intOf(json['ok_count']),
      progress: json['progress'] is num ? json['progress'] as num : 0,
      error: '${json['error'] ?? ''}'.trim(),
      createdAt: _intOf(json['created_at']),
    );
  }

  final String jobId;
  final List<String> titles;

  /// 与 [titles] 下标对齐的作者（引擎没有给时为空表）。
  final List<String> authors;
  final String state;
  final int position;
  final int done;
  final int total;
  final int okCount;
  final num progress;
  final String error;
  final int createdAt;

  /// 还在队列里（运行中 / 排队中），界面上要给「取消」按钮。
  bool get active => state == 'running' || state == 'queued';
}

int _intOf(Object? raw) {
  if (raw is num) return raw.toInt();
  if (raw is String) return int.tryParse(raw) ?? 0;
  return 0;
}

/// 进度行文案：「正在下载《书名》· 第 2 / 5 本」（没有总数时只显示书名）。
String downloadProgressLine(String title, int done, int total) {
  final String name = title.trim().isEmpty ? '书籍' : title.trim();
  if (total > 0) {
    final int x = (done + 1).clamp(1, total);
    return '正在下载《$name》· 第 $x / $total 本';
  }
  return '正在下载《$name》';
}

/// 轮询中的提示文案：有总数时带「第 X / Y 本」，没有时退回「已用 N 秒」。
String downloadTickText(String title, int done, int total, int seconds) {
  if (total > 0) {
    final int x = (done + 1).clamp(1, total);
    return '正在下载《$title》…（第 $x / $total 本）';
  }
  return '正在下载《$title》…（已用 $seconds 秒）';
}

/// 等一个下载任务跑完：每 [tick] 问一次 `download.status`，最多等 [timeout]。
///
/// 同时把进度同步到系统通知栏（安卓）：开始 `show`、每轮 `update`、结束时 `hide`；
/// 没有通知通道时静默跳过。
///
/// 返回值：`done` / `failed`（引擎三态）、`timeout`（超时）、`cancelled`（调用方取消）。
/// [onTick] 在每轮轮询时回调（状态 + 给界面看的文案）。
///
/// v3.11 AC3：任务在排队（`state == "queued"`）时不算失败——只是没轮到，
/// 超时放宽到 30 分钟；排队期间进度文案显示「排队中（第 N 位）」。
Future<DownloadJobStatus> waitDownloadJob(
  NativeBridge bridge, {
  required String jobId,
  required String title,
  Duration tick = const Duration(milliseconds: 700),
  Duration timeout = const Duration(minutes: 10),
  void Function(DownloadJobStatus status, String message)? onTick,
  bool Function()? isCancelled,
}) async {
  if (isCancelled != null && isCancelled()) {
    return const DownloadJobStatus(state: 'cancelled');
  }
  final DateTime started = DateTime.now();
  await DownloadNotification.show('每日书单', '正在下载《$title》…');
  // v3.11 AC3：见过一次排队就把超时放宽到 30 分钟（排队只是没轮到）。
  bool sawQueued = false;
  try {
    while (true) {
      if (isCancelled != null && isCancelled()) {
        return const DownloadJobStatus(state: 'cancelled');
      }
      Map<String, dynamic> res;
      try {
        res = await bridge.call(
          'download.status',
          <String, dynamic>{'job_id': jobId},
        );
      } catch (_) {
        return const DownloadJobStatus(state: 'failed', error: '读取下载进度失败');
      }
      if (res['ok'] != true) {
        return DownloadJobStatus(
          state: 'failed',
          error: '${res['error'] ?? '未知错误'}',
        );
      }
      final DownloadJobStatus status = DownloadJobStatus.fromJson(res);
      if (status.finished) return status;
      if (status.queued) sawQueued = true;
      final Duration limit = sawQueued ? const Duration(minutes: 30) : timeout;
      if (!DateTime.now().isBefore(started.add(limit))) {
        return const DownloadJobStatus(state: 'timeout');
      }
      final int secs = DateTime.now().difference(started).inSeconds;
      final String name = status.current.isNotEmpty ? status.current : title;
      final String message = status.queued
          ? status.progressText
          : (status.note.isNotEmpty
              ? status.note
              : downloadTickText(name, status.done, status.total, secs));
      DownloadNotification.update(
        '每日书单',
        status.queued
            ? status.progressText
            : downloadProgressLine(name, status.done, status.total),
      );
      onTick?.call(status, message);
      await Future<void>.delayed(tick);
    }
  } finally {
    await DownloadNotification.hide();
  }
}

/// 等后台下载任务结束：每 [tick] 问一次 `download.status`，最多等 [timeout]。
///
/// 引擎的单本失败原因自带「下载失败：」前缀（`NetError::Download` 的文案），
/// 调用方提示时还会再加一次前缀；这里统一去掉，避免出现「下载失败：下载失败：…」。
String _stripDownloadPrefix(String raw) {
  String text = raw.trim();
  for (final String prefix in const <String>['下载失败：', '下载失败:']) {
    if (text.startsWith(prefix)) {
      text = text.substring(prefix.length).trim();
      break;
    }
  }
  return text;
}

/// 单本下载用（推荐卡片 / 详情页 / 搜索结果）；多本进度看 [waitDownloadJob]。
/// [onTick] 在每轮轮询时回调，用于刷新界面上的进度文案。
///
/// 返回值口径：
/// - `state == 'done'` 且 `ok == true`：下载成功，`result` 是单本结果；
/// - `state == 'done'` 但 `results[0].ok == false`：下载失败，`error` 是原因；
/// - `state == 'failed'`：引擎说下载失败，`error` 有原因；
/// - `state == 'timeout'`：超时（任务可能还在后台跑，去 Z-Library 页看）。
Future<DownloadPoll> waitDownload(
  NativeBridge bridge, {
  required String jobId,
  required String title,
  Duration tick = const Duration(milliseconds: 700),
  Duration timeout = const Duration(minutes: 10),
  void Function(String message)? onTick,
  bool Function()? isCancelled,
}) async {
  final DownloadJobStatus job = await waitDownloadJob(
    bridge,
    jobId: jobId,
    title: title,
    tick: tick,
    timeout: timeout,
    onTick: (DownloadJobStatus status, String message) => onTick?.call(message),
    isCancelled: isCancelled,
  );
  final List<Map<String, dynamic>> results = job.results;
  DownloadPoll withMeta(String state, {bool ok = false, Map<String, dynamic>? result, String? error}) {
    return DownloadPoll(
      state: state,
      ok: ok,
      result: result,
      error: error,
      okCount: job.okCount,
      quotaRemaining: job.quotaRemaining,
      progress: job.progress,
      done: job.done,
      total: job.total,
    );
  }

  if (job.state == 'done') {
    if (results.isEmpty) {
      return withMeta('failed', error: '没有返回下载结果');
    }
    final Map<String, dynamic> first = results.first;
    if (first['ok'] != true) {
      final String reason = _stripDownloadPrefix('${first['error'] ?? ''}');
      return withMeta('failed', error: reason.isEmpty ? '下载失败' : reason);
    }
    return withMeta('done', ok: true, result: first);
  }
  if (job.state == 'failed' || job.state == 'error') {
    final String reason = _stripDownloadPrefix(job.error ?? '');
    final String firstError = results.isEmpty
        ? ''
        : _stripDownloadPrefix('${results.first['error'] ?? ''}');
    // 单本的具体原因优先（例如「没有可下载的版本」），没有再退回整批的错误。
    final String message = firstError.isNotEmpty
        ? firstError
        : (reason.isNotEmpty ? reason : '下载失败');
    return withMeta('failed', error: message);
  }
  return withMeta(job.state);
}
