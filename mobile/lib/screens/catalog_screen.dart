import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/api_client.dart';
import '../api/gateway.dart';
import '../api/models.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/book_card.dart';
import '../widgets/download_wait.dart';
import '../widgets/tag_chip.dart';

/// 线上书库目录：横向标签筛选 + 搜索 + 下拉刷新 + 分页。
///
/// 数据优先来自 Rust 引擎同步来的真实 Z-Library 书库（`catalog.tags` /
/// `catalog.search`）；进页面先显示上次同步的结果，再按同步状态后台刷新一次。
class CatalogScreen extends StatefulWidget {
  const CatalogScreen({
    super.key,
    required this.client,
    required this.onSessionLost,
    this.bridge,
  });

  final BooksGateway client;
  final VoidCallback onSessionLost;
  final NativeBridge? bridge;

  /// 空态文案：书库为空时提示先登录 Z-Library 再下拉刷新。
  ///
  /// 未登录（或引擎取不到 Z-Library 状态）时额外点明「先登录」这一步。
  static String emptyHint({required bool loggedIn}) {
    if (!loggedIn) {
      return '还没有同步到你的 Z-Library 书库：请先在『我的 → Z-Library』登录，'
          '然后下拉刷新。';
    }
    return '还没有匹配的书：请确认已在『我的 → Z-Library』登录，然后下拉刷新。';
  }

  @override
  State<CatalogScreen> createState() => _CatalogScreenState();
}

class _CatalogScreenState extends State<CatalogScreen> {
  static const int _pageSize = 24;
  static const String _allTag = '全部';

  /// 上次成功同步超过这个秒数（6 小时）就重新同步一次。
  static const int _syncTtlSecs = 21600;

  /// 轮询同步进度最多问几轮（每轮 1 秒），避免同步入口异常时一直转圈。
  static const int _maxSyncRounds = 600;

  final TextEditingController _searchController = TextEditingController();

  List<TagCount> _tags = const <TagCount>[];
  final List<Map<String, dynamic>> _formats = <Map<String, dynamic>>[];
  String _format = '';
  List<CatalogBook> _books = const <CatalogBook>[];
  String _tag = _allTag;
  String _query = '';
  int _page = 1;
  int _pages = 1;
  int _total = 0;
  bool _loading = true;
  String _error = '';

  /// 正在刷新书库（同步进行中），顶部显示一行提示。
  bool _refreshingLibrary = false;
  int _seq = 0;

  /// Z-Library 是否已登录（决定空态文案要不要先提示登录）。
  bool _loggedIn = false;

  @override
  void initState() {
    super.initState();
    _loadTags();
    _loadFormats();
    _loadBooks();
    _loadLoginState();
    _ensureSynced(_seq);
  }

  @override
  void dispose() {
    _seq++;
    _searchController.dispose();
    super.dispose();
  }

  Future<void> _loadFormats() async {
    final List<Map<String, dynamic>> items = <Map<String, dynamic>>[];
    if (widget.client.isLocal) {
      final dynamic dynamicClient = widget.client;
      try {
        // 优先取 Rust 同步书库的格式（取不到时内部会回退本机引擎）。
        final List<Map<String, dynamic>> raw =
            await dynamicClient.catalogFormats();
        items.addAll(raw);
      } catch (_) {
        // 忽略：格式筛选拿不到不影响书单
      }
    } else {
      // 远程模式没有单独的格式接口，直接给常见格式（服务端会忽略不存在的格式）
      items.addAll(<Map<String, dynamic>>[
        <String, dynamic>{'ext': 'epub'}, <String, dynamic>{'ext': 'pdf'},
        <String, dynamic>{'ext': 'azw3'}, <String, dynamic>{'ext': 'txt'},
        <String, dynamic>{'ext': ''},
      ]);
    }
    if (!mounted) return;
    setState(() {
      _formats
        ..clear()
        ..addAll(items);
    });
  }

  void _selectFormat(String format) {
    if (_format == format) return;
    setState(() {
      _format = format;
      _page = 1;
    });
    _loadBooks();
  }

  Future<void> _loadTags() async {
    try {
      final List<TagCount> tags = await widget.client.catalogTags();
      if (!mounted) return;
      setState(() {
        _tags = tags;
        final bool hasAll =
            tags.any((TagCount item) => item.tag == _allTag);
        if (!hasAll) {
          _tags = <TagCount>[
            TagCount(tag: _allTag, count: _total),
            ...tags,
          ];
        }
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onSessionLost();
      }
      // 标签加载失败不阻塞书籍列表，用户仍可搜索。
    }
  }

  Future<void> _loadBooks() async {
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final CatalogPage page = await widget.client.catalog(
        tag: _tag,
        query: _query,
        page: _page,
        pageSize: _pageSize,
        format: _format,
      );
      if (!mounted) return;
      setState(() {
        _books = page.books;
        _total = page.total;
        _page = page.page < 1 ? 1 : page.page;
        _pages = page.pages < 1 ? 1 : page.pages;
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

  // ------------------------------------------------------------ 书库刷新（同步）

  /// 读一次 Z-Library 登录状态，只影响空态文案，不影响书单。
  Future<void> _loadLoginState() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return;
    try {
      final Map<String, dynamic> res = await bridge.call('zlib.status');
      if (!mounted || res['ok'] != true) return;
      setState(() => _loggedIn = res['configured'] == true);
    } catch (_) {
      // 忽略：状态取不到时按「已登录」处理，只显示通用提示。
    }
  }

  /// 下拉刷新：重新拉标签 + 书，并顺带做一次同步状态检查。
  Future<void> _refreshLibrary() async {
    _seq++;
    final int seq = _seq;
    await _loadTags();
    await _loadFormats();
    await _loadBooks();
    if (seq == _seq) await _ensureSynced(seq);
  }

  /// 进页面 / 下拉刷新时决定是否要重新同步一次 Z-Library 书库。
  ///
  /// 口径：正在同步中就直接跟着轮询；上次成功同步距今超过 6 小时、
  /// 或从未同步成功，才发起一次 `zlib.sync`（trigger: 'catalog'）。
  Future<void> _ensureSynced(int seq) async {    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return;
    Map<String, dynamic> status;
    try {
      status = await bridge.call('zlib.sync_status');
    } catch (_) {
      // 老引擎没有 sync_status：照旧只读本机已有数据。
      return;
    }
    if (seq != _seq || !mounted) return;
    if (status['ok'] != true) return;
    if (status['syncing'] == true) {
      await _pollSync(seq);
      return;
    }
    final Object? age = status['age_secs'];
    final bool neverSynced = status['sync_done'] != true &&
        (age is! num || age.toDouble() <= 0);
    final bool stale = age is! num || age.toDouble() > _syncTtlSecs;
    if (!neverSynced && !stale) return;
    Map<String, dynamic> sync;
    try {
      sync = await bridge.call(
        'zlib.sync',
        <String, dynamic>{'trigger': 'catalog', 'force': false},
      );
    } catch (_) {
      // 同步入口不可用时不阻塞列表。
      return;
    }
    if (seq != _seq || !mounted) return;
    if (sync['ok'] != true || sync['already'] == true) return;
    await _pollSync(seq);
  }

  /// 每秒问一次同步进度，顶部显示「正在刷新书库…」；结束后重新拉标签与书。
  Future<void> _pollSync(int seq) async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) return;
    setState(() => _refreshingLibrary = true);
    int rounds = 0;
    while (mounted && seq == _seq && rounds < _maxSyncRounds) {
      Map<String, dynamic> status;
      try {
        status = await bridge.call('zlib.sync_status');
      } catch (_) {
        break;
      }
      rounds++;
      if (!mounted || seq != _seq) return;
      if (status['ok'] != true) return;
      final bool syncing = status['syncing'] == true;
      final Object? lastAt = status['last_at'];
      final bool finished = !syncing &&
          (status['sync_done'] == true ||
              (lastAt is num && lastAt.toDouble() > 0));
      if (finished) {
        if (mounted) setState(() => _refreshingLibrary = false);
        await _loadTags();
        await _loadFormats();
        await _loadBooks();
        return;
      }
      try {
        await Future<void>.delayed(const Duration(seconds: 1));
      } catch (_) {
        return;
      }
    }
    if (mounted) setState(() => _refreshingLibrary = false);
  }

  String get _emptyHint => CatalogScreen.emptyHint(loggedIn: _loggedIn);

  void _selectTag(String tag) {
    if (_tag == tag) return;
    setState(() {
      _tag = tag;
      _page = 1;
    });
    _loadBooks();
  }

  void _submitSearch(String value) {
    final String query = value.trim();
    setState(() {
      _query = query;
      _page = 1;
    });
    _loadBooks();
  }

  void _clearSearch() {
    _searchController.clear();
    if (_query.isEmpty) return;
    _submitSearch('');
  }

  void _goPage(int page) {
    if (page < 1 || page > _pages || page == _page) return;
    setState(() => _page = page);
    _loadBooks();
  }

  Future<void> _showDetail(CatalogBook book) async {
    final NativeBridge? bridge = widget.bridge;
    final bool canDownload = bridge != null && bridge.available;
    String progress = '';
    bool downloading = false;
    await showDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) {
        return StatefulBuilder(
          builder: (BuildContext ctx, StateSetter setLocal) {
            return AlertDialog(
              title: Text(book.title.isEmpty ? '未命名' : book.title),
              content: SingleChildScrollView(
                child: Column(
                  mainAxisSize: MainAxisSize.min,
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    _detailRow('作者', book.author.isEmpty ? '佚名' : book.author),
                    if (book.category.isNotEmpty)
                      _detailRow('分类', book.category),
                    if (book.year.isNotEmpty) _detailRow('年份', book.year),
                    if (book.publisher.isNotEmpty)
                      _detailRow('出版社', book.publisher),
                    if (book.language.isNotEmpty)
                      _detailRow('语言', book.language),
                    if (book.fileExt.isNotEmpty)
                      _detailRow('格式', book.fileExt.toUpperCase()),
                    if (book.filesize.isNotEmpty)
                      _detailRow('大小', book.filesize),
                    if (book.rating != null)
                      _detailRow('评分', book.rating!.toStringAsFixed(1)),
                    if (progress.isNotEmpty)
                      Padding(
                        padding: const EdgeInsets.only(top: 6),
                        child: Text(
                          progress,
                          style: TextStyle(
                            fontSize: 12,
                            color: kInk,
                            height: 1.4,
                            fontWeight: FontWeight.w600,
                          ),
                        ),
                      ),
                  ],
                ),
              ),
              actions: <Widget>[
                TextButton(
                  onPressed: () => Navigator.of(dialogContext).pop(),
                  child: const Text('关闭'),
                ),
                if (book.zlibUrl.isNotEmpty)
                  TextButton(
                    onPressed: () async {
                      await Clipboard.setData(
                        ClipboardData(text: book.zlibUrl),
                      );
                      if (!dialogContext.mounted) return;
                      Navigator.of(dialogContext).pop();
                      if (!mounted) return;
                      _showSnack('链接已复制');
                    },
                    child: const Text('复制链接'),
                  ),
                if (canDownload)
                  FilledButton(
                    onPressed: downloading
                        ? null
                        : () async {
                            final String title = book.title.trim();
                            if (title.isEmpty) return;
                            setLocal(() {
                              downloading = true;
                              progress = '正在下载《$title》…';
                            });
                            try {
                              // 与推荐页搜索结果的「下载」走同一套：后台下载 + 成功后自动进书架。
                              final Map<String, dynamic> res = await bridge.call(
                                'download.run',
                                <String, dynamic>{
                                  'items': <Map<String, dynamic>>[
                                    <String, dynamic>{
                                      'title': title,
                                      'author': book.author.trim(),
                                      'cover': '',
                                      'format': book.fileExt.trim(),
                                    },
                                  ],
                                  'auto_shelve': true,
                                  'status': 'want',
                                },
                              );
                              if (!ctx.mounted) return;
                              if (res['ok'] != true) {
                                setLocal(() {
                                  downloading = false;
                                  progress = '下载失败：${res['error'] ?? '未知错误'}';
                                });
                                return;
                              }
                              final String jobId = '${res['job_id'] ?? ''}';
                              if (jobId.isEmpty) {
                                setLocal(() {
                                  downloading = false;
                                  progress = '下载失败：引擎没有返回下载任务号';
                                });
                                return;
                              }
                              final DownloadPoll poll = await waitDownload(
                                bridge,
                                jobId: jobId,
                                title: title,
                                onTick: (String message) {
                                  if (ctx.mounted) setLocal(() => progress = message);
                                },
                                isCancelled: () => !ctx.mounted,
                              );
                              if (!ctx.mounted || poll.state == 'cancelled') return;
                              if (poll.state == 'done' && poll.ok) {
                                setLocal(() {
                                  downloading = false;
                                  progress = '已下载并加入书架：《$title》';
                                });
                                if (mounted) _showSnack('已下载并加入书架：$title');
                              } else {
                                final String why = poll.state == 'timeout'
                                    ? '下载超时，可稍后在 Z-Library 页查看'
                                    : '${poll.error ?? '下载失败'}';
                                setLocal(() {
                                  downloading = false;
                                  progress = '下载失败：$why';
                                });
                              }
                            } catch (e) {
                              if (ctx.mounted) {
                                setLocal(() {
                                  downloading = false;
                                  progress = '下载出错：$e';
                                });
                              }
                            }
                          },
                    child: Text(downloading ? '下载中…' : '下载'),
                  ),
              ],
            );
          },
        );
      },
    );
  }

  Widget _detailRow(String label, String value) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          SizedBox(
            width: 72,
            child: Text(
              label,
              style: TextStyle(fontSize: 12, color: kMuted),
            ),
          ),
          Expanded(
            child: Text(
              value,
              style: TextStyle(fontSize: 12, color: kInk, height: 1.4),
            ),
          ),
        ],
      ),
    );
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message)),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('线上书库'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading ? null : _loadBooks,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: Column(
        children: <Widget>[
          if (_refreshingLibrary) _buildSyncingBar(),
          _buildSearchBar(),
          _buildTagBar(),
          _buildFormatBar(),
          _buildCountBar(),
          Expanded(
            child: RefreshIndicator(
              onRefresh: _refreshLibrary,
              child: _buildContent(),
            ),
          ),
          _buildPager(),
        ],
      ),
    );
  }

  Widget _buildSyncingBar() {
    return Container(
      width: double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 6),
      color: kPrimary.withValues(alpha: 0.12),
      child: Row(
        children: <Widget>[
          SizedBox(
            width: 12,
            height: 12,
            child: CircularProgressIndicator(strokeWidth: 2),
          ),
          const SizedBox(width: 8),
          Text(
            '正在刷新书库…',
            style: TextStyle(fontSize: 12, color: kInk),
          ),
        ],
      ),
    );
  }

  Widget _buildSearchBar() {
    return Padding(
      padding: const EdgeInsets.fromLTRB(12, 8, 12, 4),
      child: TextField(
        controller: _searchController,
        textInputAction: TextInputAction.search,
        onSubmitted: _submitSearch,
        decoration: InputDecoration(
          hintText: '搜索书名 / 作者',
          prefixIcon: const Icon(Icons.search),
          suffixIcon: IconButton(
            onPressed: _clearSearch,
            tooltip: '清除搜索',
            icon: const Icon(Icons.close, size: 18),
          ),
          border: const OutlineInputBorder(),
          isDense: true,
        ),
      ),
    );
  }

  Widget _buildTagBar() {
    if (_tags.isEmpty) {
      return const SizedBox(height: 8);
    }
    return SizedBox(
      height: 48,
      child: ListView.builder(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 6),
        itemCount: _tags.length,
        itemBuilder: (BuildContext context, int index) {
          final TagCount tag = _tags[index];
          return TagChip(
            label: tag.tag,
            count: tag.count,
            selected: tag.tag == _tag,
            onTap: () => _selectTag(tag.tag),
          );
        },
      ),
    );
  }

  Widget _buildFormatBar() {
    if (_formats.isEmpty) return const SizedBox(height: 6);
    return SizedBox(
      height: 42,
      child: ListView(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
        children: _formats.map((Map<String, dynamic> item) {
          final String ext = '${item['ext'] ?? ''}';
          final bool active = ext == _format;
          final String label = ext.isEmpty ? '全部格式' : ext.toUpperCase();
          return Padding(
            padding: const EdgeInsets.only(right: 6),
            child: ChoiceChip(
              label: Text(label, style: const TextStyle(fontSize: 12)),
              selected: active,
              onSelected: (_) => _selectFormat(ext),
              visualDensity: VisualDensity.compact,
              selectedColor: kPrimary.withValues(alpha: 0.18),
            ),
          );
        }).toList(),
      ),
    );
  }

  Widget _buildCountBar() {
    return Padding(
      padding: const EdgeInsets.fromLTRB(14, 2, 14, 6),
      child: Row(
        children: <Widget>[
          Text(
            _tag == _allTag ? '共 $_total 本' : '「$_tag」共 $_total 本',
            style: TextStyle(fontSize: 12, color: kMuted),
          ),
          const Spacer(),
          if (_loading)
            const SizedBox(
              width: 14,
              height: 14,
              child: CircularProgressIndicator(strokeWidth: 2),
            ),
        ],
      ),
    );
  }

  Widget _buildContent() {
    if (_loading && _books.isEmpty) {
      return Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            CircularProgressIndicator(color: kPrimary),
            SizedBox(height: 12),
            Text('正在读取线上书库…', style: TextStyle(color: kMuted)),
          ],
        ),
      );
    }
    if (_error.isNotEmpty && _books.isEmpty) {
      return ListView(
        padding: const EdgeInsets.all(24),
        children: <Widget>[
          const SizedBox(height: 40),
          const Icon(Icons.cloud_off, size: 48, color: kDanger),
          const SizedBox(height: 12),
          Text(
            _error,
            textAlign: TextAlign.center,
            style: TextStyle(fontSize: 13, color: kInk, height: 1.6),
          ),
          const SizedBox(height: 16),
          Center(
            child: OutlinedButton.icon(
              onPressed: _loadBooks,
              icon: const Icon(Icons.refresh, size: 18),
              label: const Text('重试'),
            ),
          ),
        ],
      );
    }
    if (_books.isEmpty) {
      return ListView(
        padding: const EdgeInsets.all(24),
        children: <Widget>[
          SizedBox(height: 60),
          Icon(Icons.local_library_outlined, size: 48, color: kMuted),
          SizedBox(height: 12),
          Center(
            child: Text(
              _emptyHint,
              textAlign: TextAlign.center,
              style: TextStyle(fontSize: 13, color: kMuted, height: 1.6),
            ),
          ),
        ],
      );
    }
    return ListView.builder(
      physics: const AlwaysScrollableScrollPhysics(),
      padding: const EdgeInsets.fromLTRB(12, 4, 12, 12),
      itemCount: _books.length,
      itemBuilder: (BuildContext context, int index) {
        final CatalogBook book = _books[index];
        return CatalogCard(
          book: book,
          onTap: () => _showDetail(book),
        );
      },
    );
  }

  Widget _buildPager() {
    if (_total == 0) return const SizedBox.shrink();
    return Container(
      decoration: BoxDecoration(
        color: kCard,
        border: Border(top: BorderSide(color: kLine)),
      ),
      child: SafeArea(
        top: false,
        child: Padding(
          padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 2),
          child: Row(
            mainAxisAlignment: MainAxisAlignment.center,
            children: <Widget>[
              IconButton(
                onPressed: _page > 1 && !_loading
                    ? () => _goPage(_page - 1)
                    : null,
                tooltip: '上一页',
                icon: const Icon(Icons.chevron_left),
              ),
              Text(
                '$_page / $_pages',
                style: TextStyle(fontSize: 13, color: kInk),
              ),
              IconButton(
                onPressed: _page < _pages && !_loading
                    ? () => _goPage(_page + 1)
                    : null,
                tooltip: '下一页',
                icon: const Icon(Icons.chevron_right),
              ),
            ],
          ),
        ),
      ),
    );
  }
}
