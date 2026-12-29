import 'dart:async';

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'download_wait.dart' show QueueJob;

/// 下载队列面板（v3.11 AC3）：列出运行中 / 排队中 / 最近结束的任务。
///
/// 每 1 秒调一次 `download.queue` 刷新；排队中或下载中的条目带「取消」按钮
/// （调 `download.cancel`）。引擎不可用时只给提示，不抛异常。
Future<void> showDownloadQueueSheet(BuildContext context, NativeBridge? bridge) {
  return showModalBottomSheet<void>(
    context: context,
    backgroundColor: kCard,
    isScrollControlled: true,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (BuildContext sheetContext) =>
        _DownloadQueueSheet(bridge: bridge),
  );
}

class _DownloadQueueSheet extends StatefulWidget {
  const _DownloadQueueSheet({this.bridge});

  final NativeBridge? bridge;

  @override
  State<_DownloadQueueSheet> createState() => _DownloadQueueSheetState();
}

class _DownloadQueueSheetState extends State<_DownloadQueueSheet> {
  static const Duration _tick = Duration(seconds: 1);

  Timer? _timer;
  bool _loading = true;
  String _error = '';
  bool _busyCancel = false;
  List<QueueJob> _running = const <QueueJob>[];
  List<QueueJob> _queued = const <QueueJob>[];
  List<QueueJob> _recent = const <QueueJob>[];

  @override
  void initState() {
    super.initState();
    _refresh();
    _timer = Timer.periodic(_tick, (_) => _refresh());
  }

  @override
  void dispose() {
    _timer?.cancel();
    _timer = null;
    super.dispose();
  }

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  Future<void> _refresh() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '需要本机引擎';
        });
      }
      return;
    }
    try {
      final Map<String, dynamic> res = await bridge.call('download.queue');
      if (!mounted) return;
      setState(() {
        _loading = false;
        if (res['ok'] != true) {
          _error = '${res['error'] ?? '读取下载队列失败'}';
          return;
        }
        _error = '';
        _running = _parse(res['running']);
        _queued = _parse(res['queued']);
        _recent = _parse(res['recent']);
      });
    } catch (_) {
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '读取下载队列失败';
        });
      }
    }
  }

  List<QueueJob> _parse(Object? raw) {
    if (raw is! List) return const <QueueJob>[];
    return raw
        .whereType<Map>()
        .map((Map e) => QueueJob.fromJson(Map<String, dynamic>.from(e)))
        .toList(growable: false);
  }

  Future<void> _cancel(QueueJob job) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _busyCancel) return;
    setState(() => _busyCancel = true);
    try {
      final Map<String, dynamic> res =
          await bridge.call('download.cancel', <String, dynamic>{
        'job_id': job.jobId,
      });
      if (!mounted) return;
      if (res['ok'] != true) {
        _snack('${res['error'] ?? '取消失败'}');
        return;
      }
      _snack('已取消');
      await _refresh();
    } catch (e) {
      if (mounted) _snack('取消失败：$e');
    } finally {
      if (mounted) setState(() => _busyCancel = false);
    }
  }

  void _snack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  /// 一条任务的「状态文案」（进度 / 排队 / 完成 / 失败原因 / 已取消）。
  String _statusText(QueueJob job) {
    switch (job.state) {
      case 'running':
        final int pct = (job.progress * 100).round().clamp(0, 100);
        return '下载中 $pct%';
      case 'queued':
        return '排队第 ${job.position}';
      case 'done':
        return '已完成';
      case 'failed':
        if (job.error.isEmpty) return '下载失败';
        // 引擎的错误文案有时自带「下载失败」开头，不再重复加前缀。
        return job.error.startsWith('下载失败') ? job.error : '下载失败：${job.error}';
      default:
        return job.error.isNotEmpty ? job.error : job.state;
    }
  }

  /// 一个任务行的标题（多本任务用「、」连接）。
  String _titleText(QueueJob job) {
    if (job.titles.isEmpty) return '未命名';
    if (job.titles.length <= 2) return job.titles.join('、');
    return '${job.titles.first} 等 ${job.titles.length} 本';
  }

  @override
  Widget build(BuildContext context) {
    final double maxHeight = MediaQuery.of(context).size.height * 0.75;
    return SafeArea(
      child: SizedBox(
        height: maxHeight,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Padding(
              padding: const EdgeInsets.fromLTRB(20, 16, 12, 4),
              child: Row(
                children: <Widget>[
                  Text('下载队列',
                      style: TextStyle(
                          fontSize: 15,
                          fontWeight: FontWeight.w700,
                          color: kInk)),
                  const Spacer(),
                  IconButton(
                    tooltip: '关闭',
                    onPressed: () => Navigator.of(context).pop(),
                    icon: Icon(Icons.close, size: 20, color: kMuted),
                  ),
                ],
              ),
            ),
            if (_error.isNotEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 8, 20, 8),
                child: Text(_error,
                    style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
              )
            else if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 20),
                child: Center(child: CircularProgressIndicator(color: kPrimary)),
              )
            else if (_running.isEmpty && _queued.isEmpty && _recent.isEmpty)
              Padding(
                padding: const EdgeInsets.fromLTRB(20, 24, 20, 24),
                child: Text('队列为空',
                    style: TextStyle(fontSize: 13, color: kMuted, height: 1.5)),
              )
            else
              Expanded(
                child: ListView(
                  padding: const EdgeInsets.fromLTRB(16, 0, 16, 16),
                  children: <Widget>[
                    if (_running.isNotEmpty) _section('正在下载', _running),
                    if (_queued.isNotEmpty) _section('排队中', _queued),
                    if (_recent.isNotEmpty) _section('最近结束', _recent),
                  ],
                ),
              ),
          ],
        ),
      ),
    );
  }

  Widget _section(String title, List<QueueJob> jobs) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Padding(
          padding: const EdgeInsets.fromLTRB(4, 12, 4, 6),
          child: Text(title,
              style: TextStyle(
                  fontSize: 11, color: kMuted, letterSpacing: 1)),
        ),
        ...jobs.map(_jobRow),
      ],
    );
  }

  Widget _jobRow(QueueJob job) {
    final bool active = job.active;
    return Container(
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.fromLTRB(10, 8, 6, 8),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: kLine),
      ),
      child: Row(
        children: <Widget>[
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(
                  _titleText(job),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                      fontSize: 12.5,
                      color: kInk,
                      fontWeight: FontWeight.w600),
                ),
                const SizedBox(height: 2),
                Text(
                  _statusText(job),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                  style: TextStyle(
                      fontSize: 11,
                      color: job.state == 'failed' ? kDanger : kMuted,
                      height: 1.4),
                ),
              ],
            ),
          ),
          if (active)
            TextButton(
              onPressed: _busyCancel ? null : () => _cancel(job),
              style: TextButton.styleFrom(
                foregroundColor: kDanger,
                padding: const EdgeInsets.symmetric(horizontal: 8),
                minimumSize: const Size(0, 32),
              ),
              child: const Text('取消', style: TextStyle(fontSize: 12)),
            ),
        ],
      ),
    );
  }
}
