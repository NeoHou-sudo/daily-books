import 'dart:async';

import '../rust/native_bridge.dart';

/// 后台下载任务的一次轮询结果。
///
/// [state] 取 `running` / `done` / `failed`；[ok] 为 true 时 [result] 里有
/// `file` / `ext` 等下载产物。
class DownloadPoll {
  const DownloadPoll({
    required this.state,
    this.ok = false,
    this.result,
    this.error,
  });

  final String state;
  final bool ok;

  /// 下载成功时的单本结果（`file` / `ext` / `size` / `ok` …）。
  final Map<String, dynamic>? result;

  /// `state == 'failed'` 时的原因。
  final String? error;
}

/// 等后台下载任务结束：每 [tick] 问一次 `download.status`，最多等 [timeout]。
///
/// 抽自书籍详情页的 `_waitDownload`，推荐页搜索结果下载复用它。
/// [onTick] 在每轮轮询时回调，用于刷新界面上的「已用 X 秒」。
///
/// 返回值口径：
/// - `state == 'done'` 且 `ok == true`：下载成功，`result` 是单本结果；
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
  final DateTime started = DateTime.now();
  final DateTime deadline = started.add(timeout);
  while (DateTime.now().isBefore(deadline)) {
    if (isCancelled != null && isCancelled()) {
      return const DownloadPoll(state: 'cancelled');
    }
    Map<String, dynamic> res;
    try {
      res = await bridge.call(
        'download.status',
        <String, dynamic>{'job_id': jobId},
      );
    } catch (_) {
      return const DownloadPoll(state: 'failed', error: '读取下载进度失败');
    }
    if (res['ok'] != true) {
      return DownloadPoll(
        state: 'failed',
        error: '${res['error'] ?? '未知错误'}',
      );
    }
    final String state = '${res['state'] ?? ''}';
    final List<dynamic> results = res['results'] is List
        ? res['results'] as List
        : <dynamic>[];
    if (state == 'done') {
      if (results.isEmpty || results.first is! Map) {
        return const DownloadPoll(state: 'failed', error: '没有返回下载结果');
      }
      return DownloadPoll(
        state: 'done',
        ok: true,
        result: Map<String, dynamic>.from(results.first as Map),
      );
    }
    if (state == 'failed' || state == 'error') {
      final String reason =
          (results.isNotEmpty && results.first is Map)
              ? '${(results.first as Map)['error'] ?? ''}'
              : '';
      return DownloadPoll(state: 'failed', error: reason);
    }
    final int secs = DateTime.now().difference(started).inSeconds;
    onTick?.call('正在下载《$title》…（已用 $secs 秒）');
    await Future<void>.delayed(tick);
  }
  return const DownloadPoll(state: 'timeout');
}

/// 下载成功后「加入书架」，返回 `{ok, error}`。
///
/// [format] 与 [filePath] 是下载结果里的扩展名与文件位置，
/// 有了之后书架里能直接点开阅读。
Future<Map<String, dynamic>> addToShelfAfterDownload(
  NativeBridge bridge, {
  required String title,
  String author = '',
  String cover = '',
  String category = '',
  String format = '',
  String filePath = '',
  Map<String, dynamic> extra = const <String, dynamic>{},
}) async {
  final Map<String, dynamic> params = <String, dynamic>{
    'title': title,
    'author': author,
    'cover': cover,
    'category': category,
    'status': 'reading',
    ...extra,
  };
  if (format.isNotEmpty) params['format'] = format;
  if (filePath.isNotEmpty) params['file_path'] = filePath;
  return bridge.call('bookshelf.add', params);
}