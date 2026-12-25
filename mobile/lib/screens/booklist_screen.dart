import 'dart:async';

import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api/api_client.dart';
import '../api/gateway.dart';
import '../api/models.dart';
import '../theme/app_theme.dart';
import '../widgets/book_card.dart';
import '../widgets/quota_bar.dart';

/// 今日书单：下拉刷新、多选、全选/反选、下载并轮询进度。
class BookListScreen extends StatefulWidget {
  const BookListScreen({
    super.key,
    required this.client,
    required this.onSessionLost,
  });

  final BooksGateway client;
  final VoidCallback onSessionLost;

  @override
  State<BookListScreen> createState() => _BookListScreenState();
}

class _BookListScreenState extends State<BookListScreen> {
  List<Book> _books = const <Book>[];
  final Set<String> _selected = <String>{};
  final Map<String, DownloadResult> _results = <String, DownloadResult>{};
  final Map<String, String> _verdicts = <String, String>{};

  Quota? _quota;
  bool _loading = true;
  String _error = '';

  String _jobId = '';
  String _jobState = '';
  int _total = 0;
  int _finished = 0;
  Timer? _timer;
  bool _polling = false;
  int _pollFailures = 0;

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _timer?.cancel();
    super.dispose();
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final List<Book> books = await widget.client.todayBooks();
      Quota? quota;
      if (!widget.client.isLocal) {
        try {
          quota = await widget.client.quota();
        } on ApiException {
          // 额度拿不到不影响看书单。
        }
      }
      if (!mounted) return;
      setState(() {
        _books = books;
        if (quota != null) _quota = quota;
        _selected.removeWhere((String title) =>
            !books.any((Book book) => book.title == title));
        _loading = false;
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onSessionLost();
        return;
      }
      setState(() {
        _error = error.message;
        _loading = false;
      });
    }
  }

  void _toggle(Book book) {
    setState(() {
      if (!_selected.remove(book.title)) {
        _selected.add(book.title);
      }
    });
  }

  void _selectAll() {
    setState(() {
      _selected
        ..clear()
        ..addAll(_books.map((Book book) => book.title));
    });
  }

  void _invertSelection() {
    setState(() {
      final Set<String> next = <String>{};
      for (final Book book in _books) {
        if (!_selected.contains(book.title)) next.add(book.title);
      }
      _selected
        ..clear()
        ..addAll(next);
    });
  }

  /// 换一批：请求新的一组书，保留当前的勾选状态（只清理已不存在的）。
  Future<void> _reshuffle() async {
    if (_loading) return;
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final List<Book> books = await widget.client.reshuffleBooks();
      if (!mounted) return;
      setState(() {
        _books = books;
        _selected.removeWhere((String title) =>
            !books.any((Book book) => book.title == title));
        _loading = false;
      });
    } on ApiException catch (e) {
      if (!mounted) return;
      setState(() {
        _error = e.message;
        _loading = false;
      });
    }
  }

  Future<void> _feedback(Book book, String verdict) async {
    try {
      await widget.client.feedback(book.title, verdict);
      if (!mounted) return;
      setState(() => _verdicts[book.title] = verdict);
      _showSnack(verdict == 'like' ? '已记录：喜欢，口味模型已更新' : '已记录：不感兴趣');
      if (verdict == 'dislike') {
        await _load(); // 被踩的书会从书单移除，并按设置自动补位
      }
    } on ApiException catch (error) {
      if (!mounted) return;
      _showSnack(error.message);
    }
  }

  Future<void> _openInBrowser() async {
    if (_selected.isEmpty) return;
    final List<Book> picked = _books.where((Book b) => _selected.contains(b.title)).toList();
    int opened = 0;
    for (final Book book in picked) {
      final Uri? uri = Uri.tryParse(book.zlibUrl);
      if (uri == null) continue;
      try {
        final bool ok = await launchUrl(uri, mode: LaunchMode.externalApplication);
        if (ok) opened++;
      } catch (_) {
        // 没有浏览器时继续尝试下一本
      }
    }
    if (!mounted) return;
    _showSnack(opened > 0
        ? '已用浏览器打开 $opened 个 Z-Library 页面，请在浏览器里完成下载。'
        : '无法打开浏览器。请确认系统有可用浏览器。');
  }

  Future<void> _startDownload() async {
    if (_selected.isEmpty || _jobState == 'running') return;
    if (widget.client.isLocal) {
      await _openInBrowser();
      return;
    }
    setState(() => _error = '');
    try {
      final DownloadStart start =
          await widget.client.startDownload(_selected.toList());
      if (!mounted) return;
      setState(() {
        _jobId = start.jobId;
        _jobState = 'running';
        _total = start.total > 0 ? start.total : _selected.length;
        _finished = 0;
        _pollFailures = 0;
        _results.clear();
      });
      _startPolling();
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onSessionLost();
        return;
      }
      setState(() => _error = error.message);
      _showSnack(error.message);
    }
  }

  void _startPolling() {
    _timer?.cancel();
    _timer = Timer.periodic(const Duration(seconds: 2), (_) => _poll());
    _poll();
  }

  Future<void> _poll() async {
    if (_polling || _jobId.isEmpty) return;
    _polling = true;
    try {
      final DownloadJob job = await widget.client.downloadJob(_jobId);
      _pollFailures = 0;
      if (!mounted) return;
      setState(() {
        _jobState = job.state;
        _total = job.total > 0 ? job.total : _total;
        _finished = job.finished;
        for (final DownloadResult result in job.results) {
          _results[result.title] = result;
        }
      });
      if (!job.isRunning) {
        _timer?.cancel();
        _timer = null;
        _refreshQuota();
        _showSnack(_summaryText(job));
      }
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        _timer?.cancel();
        _timer = null;
        widget.onSessionLost();
        return;
      }
      _pollFailures++;
      if (_pollFailures >= 3) {
        _timer?.cancel();
        _timer = null;
        setState(() {
          _jobState = 'failed';
          _error = '进度查询失败：${error.message}';
        });
      }
    } finally {
      _polling = false;
    }
  }

  Future<void> _refreshQuota() async {
    if (widget.client.isLocal) return;
    try {
      final Quota quota = await widget.client.quota();
      if (!mounted) return;
      setState(() => _quota = quota);
    } on ApiException {
      // 忽略：额度刷新失败不影响下载结果展示。
    }
  }

  String _summaryText(DownloadJob job) {
    if (job.state == 'failed') return '下载任务失败，请到后端后台查看原因。';
    final int okCount = job.results.where((DownloadResult r) => r.ok).length;
    final int failCount = job.results.length - okCount;
    if (failCount > 0) {
      return '下载完成：成功 $okCount 本，失败 $failCount 本。';
    }
    return '下载完成：共 $okCount 本，文件已保存到后端那台机器的下载目录。';
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message)),
    );
  }

  BookDownloadState _stateFor(Book book) {
    final DownloadResult? result = _results[book.title];
    if (result != null) {
      return result.ok ? BookDownloadState.done : BookDownloadState.failed;
    }
    if (_selected.contains(book.title)) {
      return _jobState == 'running'
          ? BookDownloadState.queued
          : BookDownloadState.selected;
    }
    return BookDownloadState.idle;
  }

  String _detailFor(Book book) {
    final DownloadResult? result = _results[book.title];
    if (result == null) return '';
    return result.statusText;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('今日书单'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading ? null : _load,
            tooltip: '刷新书单',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: Column(
        children: <Widget>[
          if (_quota != null && !widget.client.isLocal)
            QuotaBar(
              used: _quota!.used,
              limit: _quota!.limit,
              remaining: _quota!.remaining,
              resetText: _quota!.resetText,
              margin: const EdgeInsets.fromLTRB(12, 8, 12, 4),
            ),
          if (_jobState == 'running') _buildProgress(),
          if (_error.isNotEmpty && _books.isNotEmpty)
            _buildInlineError(_error),
          Expanded(child: _buildBody()),
        ],
      ),
      bottomNavigationBar: _buildDownloadBar(),
    );
  }

  Widget _buildProgress() {
    final double? value =
        _total <= 0 ? null : (_finished / _total).clamp(0.0, 1.0).toDouble();
    return Container(
      margin: const EdgeInsets.fromLTRB(12, 4, 12, 4),
      padding: const EdgeInsets.fromLTRB(12, 10, 12, 10),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              const Icon(Icons.downloading, size: 16, color: kPrimary),
              const SizedBox(width: 6),
              Text(
                '正在下载 $_finished / $_total',
                style: const TextStyle(fontSize: 13, color: kInk),
              ),
            ],
          ),
          const SizedBox(height: 8),
          ClipRRect(
            borderRadius: BorderRadius.circular(4),
            child: LinearProgressIndicator(
              minHeight: 6,
              value: value,
              backgroundColor: kLine,
              valueColor: const AlwaysStoppedAnimation<Color>(kPrimary),
            ),
          ),
          const SizedBox(height: 6),
          const Text(
            '离线模式：下载会打开浏览器，由 Z-Library 网页完成。',
            style: TextStyle(fontSize: 11, color: kMuted),
          ),
        ],
      ),
    );
  }

  Widget _buildInlineError(String message) {
    return Container(
      margin: const EdgeInsets.fromLTRB(12, 4, 12, 4),
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: const Color(0xFFF7E3DF),
        borderRadius: BorderRadius.circular(10),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          const Icon(Icons.error_outline, size: 16, color: kDanger),
          const SizedBox(width: 6),
          Expanded(
            child: Text(
              message,
              style: const TextStyle(fontSize: 12, color: kDanger, height: 1.4),
            ),
          ),
        ],
      ),
    );
  }

  Widget _buildBody() {
    if (_loading && _books.isEmpty) {
      return const Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            CircularProgressIndicator(color: kPrimary),
            SizedBox(height: 12),
            Text('正在读取今日书单…', style: TextStyle(color: kMuted)),
          ],
        ),
      );
    }
    if (_error.isNotEmpty && _books.isEmpty) {
      return _buildFullError(_error);
    }
    if (_books.isEmpty) {
      return RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          children: const <Widget>[
            SizedBox(height: 120),
            Icon(Icons.menu_book_outlined, size: 48, color: kMuted),
            SizedBox(height: 12),
            Center(
              child: Text(
                '今天还没有书单，下拉刷新试试',
                style: TextStyle(color: kMuted),
              ),
            ),
          ],
        ),
      );
    }
    return RefreshIndicator(
      onRefresh: _load,
      child: ListView.builder(
        physics: const AlwaysScrollableScrollPhysics(),
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 16),
        itemCount: _books.length,
        itemBuilder: (BuildContext context, int index) {
          final Book book = _books[index];
          return BookCard(
            book: book,
            index: index,
            selected: _selected.contains(book.title),
            state: _stateFor(book),
            detail: _detailFor(book),
            onToggle: () => _toggle(book),
            verdict: _verdicts[book.title] ?? '',
            onLike: () => _feedback(book, 'like'),
            onDislike: () => _feedback(book, 'dislike'),
          );
        },
      ),
    );
  }

  Widget _buildFullError(String message) {
    return ListView(
      physics: const AlwaysScrollableScrollPhysics(),
      padding: const EdgeInsets.all(24),
      children: <Widget>[
        const SizedBox(height: 60),
        const Icon(Icons.cloud_off, size: 48, color: kDanger),
        const SizedBox(height: 12),
        Text(
          message,
          textAlign: TextAlign.center,
          style: const TextStyle(fontSize: 13, color: kInk, height: 1.6),
        ),
        const SizedBox(height: 16),
        Center(
          child: OutlinedButton.icon(
            onPressed: _load,
            icon: const Icon(Icons.refresh, size: 18),
            label: const Text('重试'),
          ),
        ),
      ],
    );
  }

  Widget _buildDownloadBar() {
    final int selectedCount = _selected.length;
    return Container(
      decoration: const BoxDecoration(
        color: kCard,
        border: Border(top: BorderSide(color: kLine)),
      ),
      child: SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 8, 12, 10),
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: <Widget>[
              Row(
                children: <Widget>[
                  Expanded(
                    child: Text(
                      '已选 $selectedCount / ${_books.length} 本',
                      style: const TextStyle(fontSize: 13, color: kInk),
                    ),
                  ),
                  TextButton(
                    onPressed: _books.isEmpty ? null : _selectAll,
                    child: const Text('全选'),
                  ),
                  TextButton(
                    onPressed: _books.isEmpty ? null : _invertSelection,
                    child: const Text('反选'),
                  ),
                  TextButton(
                    onPressed: (_loading || _jobState == 'running')
                        ? null
                        : _reshuffle,
                    child: const Text('换一批'),
                  ),
                ],
              ),
              ElevatedButton(
                onPressed: (selectedCount == 0 ||
                        _loading ||
                        _jobState == 'running')
                    ? null
                    : _startDownload,
                style: ElevatedButton.styleFrom(
                  backgroundColor: kPrimary,
                  foregroundColor: Colors.white,
                  minimumSize: const Size.fromHeight(44),
                ),
                child: Text(
                  _jobState == 'running' ? '下载中…' : '下载选中',
                  style: const TextStyle(fontWeight: FontWeight.w600),
                ),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
