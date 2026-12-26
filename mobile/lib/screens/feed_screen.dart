import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/empty_state.dart';
import '../widgets/feed_card.dart';
import 'book_detail_screen.dart';

/// 推荐图书（手机端瀑布流）。
///
/// - 两列错落瀑布流：封面比例 2:3 / 3:4 / 4:5 按书名 hash 决定（与桌面端一致），
///   卡按累积列高贪心放进较短的一列，所以每列卡片数可以不同；
/// - 每批 12 本，距底 500px 自动加载下一批（没有任何加载按钮）；
///   到底显示「已经到底了，下拉可重新开始」，下拉刷新即重新开始；
/// - 数据源：`feed.start` / `feed.next`（Rust 侧 feed 模块按会话向后追加）；
///   老引擎没有 `feed.*` 时退回 `books.today`；
/// - 卡片自身高度固定，操作就地改状态，不重排、不丢滚动位置。
/// 追加去重：只保留 [existing] 里还没有的 [incoming]（按书名）。
///
/// 同一批里自己重复的也只保留第一条。返回实际要追加的卡片。
List<FeedItem> appendUniqueFeedItems(List<FeedItem> existing, List<FeedItem> incoming) {
  final Set<String> seen = <String>{for (final FeedItem c in existing) c.title.trim()};
  final List<FeedItem> out = <FeedItem>[];
  for (final FeedItem item in incoming) {
    final String key = item.title.trim();
    if (key.isEmpty) continue;
    if (seen.add(key)) out.add(item);
  }
  return out;
}

class FeedScreen extends StatefulWidget {
  const FeedScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<FeedScreen> createState() => _FeedScreenState();
}

class _FeedScreenState extends State<FeedScreen> {
  static const int _pageSize = 12;
  static const double _prefetchDistance = 500;

  /// 兜底链（老引擎没有 `feed.*` 时）同一方法最多换几轮。
  static const int _maxRounds = 3;

  /// 当前推荐流会话（`feed.next` 必须带上）。
  String _sessionId = '';

  final List<FeedItem> _cards = <FeedItem>[];
  final List<int> _leftIdx = <int>[];
  final List<int> _rightIdx = <int>[];

  /// 已在书架里的书名，「加入书架」直接显示已完成态。
  final Set<String> _shelved = <String>{};

  bool _loading = true;
  bool _loadingMore = false;
  bool _refreshing = false;
  bool _exhausted = true;
  int _roundsUsed = 0;
  String _error = '';

  /// 首次启动自动拉取豆瓣榜单时的提示文字（空表示没在拉）。
  String _seedText = '';

  final ScrollController _scroll = ScrollController();
  int _seq = 0;

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    _scroll.addListener(_onScroll);
    _loadShelvedTitles();
    _resetAndStart();
  }

  @override
  void dispose() {
    _scroll.dispose();
    super.dispose();
  }

  // ------------------------------------------------------------ 数据

  Future<void> _loadShelvedTitles() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res =
          await bridge.call('bookshelf.list', <String, dynamic>{
        'sort': 'added_at',
        'order': 'desc',
      });
      if (!mounted || res['ok'] != true || res['items'] is! List) return;
      final Set<String> titles = <String>{};
      for (final Object? raw in (res['items'] as List)) {
        if (raw is Map) {
          final String title = '${raw['title'] ?? ''}'.trim();
          if (title.isNotEmpty) titles.add(title);
        }
      }
      setState(() => _shelved.addAll(titles));
    } catch (_) {
      // 拿不到书架列表不影响推荐。
    }
  }

  void _onScroll() {
    if (!_scroll.hasClients) return;
    final double remaining =
        _scroll.position.maxScrollExtent - _scroll.position.pixels;
    if (remaining < _prefetchDistance &&
        !_loadingMore &&
        !_loading &&
        !_exhausted) {
      _loadMore();
    }
  }

  Future<void> _resetAndStart() async {
    final int seq = ++_seq;
    setState(() {
      _loading = true;
      _loadingMore = false;
      _error = '';
      _exhausted = false;
    });
    _cards.clear();
    _leftIdx.clear();
    _rightIdx.clear();
    _roundsUsed = 0;
    _sessionId = '';
    await _ensureCatalog(seq);
    if (seq != _seq || !mounted) return;
    final List<FeedItem> items = await _fetchStart();
    if (seq != _seq || !mounted) return;
    _applyItems(items);
    setState(() => _loading = false);
  }

  /// 书库为空时，先用豆瓣榜单把真实书目灌进去（只在首次启动发生）。
  Future<void> _ensureCatalog(int seq) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> stats =
          await bridge.call('catalog.stats', <String, dynamic>{});
      final Object? total = stats['total'];
      if (stats['ok'] == true && total is num && total > 0) return;
      if (!mounted || seq != _seq) return;
      setState(() => _seedText = '正在从豆瓣榜单取书…');
      final Map<String, dynamic> res =
          await bridge.call('catalog.seed_douban', <String, dynamic>{});
      if (!mounted || seq != _seq) return;
      setState(() {
        _seedText = '';
        if (res['ok'] != true) {
          _error = '${res['error'] ?? '暂时连不上豆瓣，点右上角刷新重试'}';
        }
      });
    } catch (_) {
      if (mounted) setState(() => _seedText = '');
    }
  }

  Future<void> _loadMore() async {
    if (_loadingMore || _loading || _exhausted) return;
    setState(() => _loadingMore = true);
    final List<FeedItem> items = await _fetchMore();
    if (!mounted) return;
    if (!_loadingMore) return;
    _applyItems(items);
    setState(() => _loadingMore = false);
  }

  void _applyItems(List<FeedItem> items) {
    if (items.isEmpty) {
      if (!_exhausted) setState(() => _exhausted = true);
      return;
    }
    // 同一次浏览内按书名去重：兜底链每一轮 reshuffle 都是从同一候选池抽，
    // 不去重的话滑着滑着就会出现同一本书。
    final List<FeedItem> fresh = appendUniqueFeedItems(_cards, items);
    if (fresh.isEmpty) {
      if (!_exhausted) setState(() => _exhausted = true);
      return;
    }
    final int start = _cards.length;
    _cards.addAll(fresh);
    items = fresh;
    for (int i = 0; i < items.length; i++) {
      // 贪心均衡：放进较短的一列。
      final bool toLeft = _columnHeight(0) <= _columnHeight(1);
      final int idx = start + i;
      if (toLeft) {
        _leftIdx.add(idx);
      } else {
        _rightIdx.add(idx);
      }
    }
    setState(() {});
  }

  double _columnHeight(int which) {
    final List<int> idxs = which == 0 ? _leftIdx : _rightIdx;
    double h = 0;
    for (final int i in idxs) {
      h += 1 / _cards[i].aspect + 96;
    }
    return h;
  }

  Future<void> _refresh() async {
    if (_refreshing || _loading) return;
    setState(() => _refreshing = true);
    await _resetAndStart();
    if (!mounted) return;
    setState(() => _refreshing = false);
  }

  /// 第一批：清掉旧会话，开新会话（下拉刷新 / 首次进入都走这里）。
  Future<List<FeedItem>> _fetchStart() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      setState(() => _error = '需要 Rust 引擎才能获取推荐');
      return <FeedItem>[];
    }
    try {
      await bridge.call('feed.reset', <String, dynamic>{});
      final Map<String, dynamic> res =
          await bridge.call('feed.start', <String, dynamic>{
        'count': _pageSize,
      });
      if (res['ok'] == true) {
        _sessionId = '${res['session_id'] ?? ''}';
        _exhausted = res['has_more'] == false;
        return _itemsFromBooklist(res);
      }
      // feed 未实现（未知方法），继续兜底。
    } catch (_) {
      // 继续兜底。
    }
    return _fetchFallback();
  }

  /// 后续批次：往同一个会话要下一批；会话过期就新开一个会话继续往后补。
  Future<List<FeedItem>> _fetchMore() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return <FeedItem>[];
    if (_sessionId.isNotEmpty) {
      try {
        final Map<String, dynamic> res =
            await bridge.call('feed.next', <String, dynamic>{
          'session_id': _sessionId,
          'count': _pageSize,
        });
        if (res['ok'] == true) {
          _exhausted = res['has_more'] == false;
          return _itemsFromBooklist(res);
        }
        // 会话过期：开新会话（前端还会按书名去重，不会出现重复卡片）。
        _sessionId = '';
        final Map<String, dynamic> restart =
            await bridge.call('feed.start', <String, dynamic>{
          'count': _pageSize,
        });
        if (restart['ok'] == true) {
          _sessionId = '${restart['session_id'] ?? ''}';
          _exhausted = restart['has_more'] == false;
          return _itemsFromBooklist(restart);
        }
      } catch (_) {
        // 继续兜底。
      }
    }
    return _fetchFallback();
  }

  /// 老引擎兜底：只有 `books.today`，同一批不重复追加，最多试几轮。
  Future<List<FeedItem>> _fetchFallback() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return <FeedItem>[];
    if (_roundsUsed >= _maxRounds) {
      _exhausted = true;
      return <FeedItem>[];
    }
    final Map<String, dynamic> res =
        await bridge.call('books.today', <String, dynamic>{
      'count': _pageSize,
    });
    if (res['ok'] != true) {
      setState(() => _error = '${res['error'] ?? '加载推荐失败'}');
      return <FeedItem>[];
    }
    _roundsUsed++;
    final List<FeedItem> items = _itemsFromBooklist(res);
    if (items.isEmpty) _exhausted = true;
    return items;
  }

  List<FeedItem> _itemsFromBooklist(Map<String, dynamic> res) {
    final List<FeedItem> items = <FeedItem>[];
    final Object? books = res['books'];
    if (books is! List) return items;
    for (final Object? raw in books) {
      if (raw is! Map) continue;
      final Map<String, dynamic> json = Map<String, dynamic>.from(raw);
      final String title = feedTextOf(json['title']);
      if (title.isEmpty) continue;
      final FeedItem item = feedItemFromJson(json, bridge: _bridge);
      // 封面为空时补设计封面（covers.design 返回 data URI）。
      items.add(item);
    }
    return items;
  }

  // ------------------------------------------------------------ 操作

  Future<void> _openBook(FeedItem item) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (BuildContext context) => BookDetailScreen(
          item: item,
          bridge: bridge,
        ),
      ),
    );
  }

  Future<void> _retryBridge() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null) return;
    setState(() {
      _loading = true;
      _error = '';
    });
    await bridge.init();
    if (!mounted) return;
    if (bridge.available) {
      await _loadShelvedTitles();
      await _resetAndStart();
    } else {
      setState(() {
        _loading = false;
        _error = bridge.lastError.isEmpty ? '仍未连接到 Rust 引擎' : bridge.lastError;
      });
    }
  }

  // ------------------------------------------------------------ 界面

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('推荐图书'),
        actions: <Widget>[
          IconButton(
            tooltip: '刷新',
            onPressed: (_loading || _refreshing) ? null : _refresh,
            icon: const Icon(Icons.refresh_rounded),
          ),
        ],
      ),
      body: _buildBody(),
    );
  }

  Widget _buildBody() {
    if (_bridge == null) {
      return EmptyState(
          kind: EmptyStateKind.engineUnavailable, onRetry: _retryBridge);
    }
    if (_loading && _cards.isEmpty) {
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            if (_seedText.isNotEmpty) ...<Widget>[
              const SizedBox(height: 14),
              Text(_seedText, style: TextStyle(color: kMuted)),
            ],
          ],
        ),
      );
    }
    if (_cards.isEmpty) {
      return EmptyState(
        kind:
            _error.isNotEmpty ? EmptyStateKind.failed : EmptyStateKind.filtered,
        message: _error.isNotEmpty ? _error : '今天没有可推荐的书，下拉刷新再试。',
        onRetry: _error.isNotEmpty ? _refresh : null,
      );
    }
    return RefreshIndicator(
      onRefresh: _refresh,
      color: kPrimary,
      child: CustomScrollView(
        controller: _scroll,
        physics: const AlwaysScrollableScrollPhysics(),
        slivers: <Widget>[
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(10, 6, 10, 10),
            sliver: SliverToBoxAdapter(child: _waterfall()),
          ),
          if (_loadingMore)
            SliverPadding(
              padding: EdgeInsets.symmetric(vertical: 14),
              sliver: SliverToBoxAdapter(
                child: Row(
                  mainAxisAlignment: MainAxisAlignment.center,
                  children: <Widget>[
                    SizedBox(
                      width: 18,
                      height: 18,
                      child: CircularProgressIndicator(
                          strokeWidth: 2.2, color: kPrimary),
                    ),
                    SizedBox(width: 8),
                    Text('加载中…',
                        style: TextStyle(fontSize: 12, color: kMuted)),
                  ],
                ),
              ),
            )
          else
            SliverPadding(
              padding: const EdgeInsets.symmetric(vertical: 16),
              sliver: SliverToBoxAdapter(child: _bottomHint()),
            ),
          SliverPadding(
            padding: EdgeInsets.only(
                bottom: 96 + MediaQuery.viewPaddingOf(context).bottom),
          ),
        ],
      ),
    );
  }

  Widget _bottomHint() {
    if (!_exhausted) {
      return const SizedBox.shrink();
    }
    return Row(
      mainAxisAlignment: MainAxisAlignment.center,
      children: <Widget>[
        Container(
          width: 40,
          height: 1,
          color: kLine,
        ),
        const SizedBox(width: 10),
        Text('已经到底了，下拉可重新开始', style: TextStyle(fontSize: 12, color: kMuted)),
        const SizedBox(width: 10),
        Container(
          width: 40,
          height: 1,
          color: kLine,
        ),
      ],
    );
  }

  /// 两列错落瀑布流。
  Widget _waterfall() {
    final double maxColHeight = math.max(_columnHeight(0), _columnHeight(1));
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        _column(_leftIdx, 0, maxColHeight),
        const SizedBox(width: 10),
        _column(_rightIdx, 1, maxColHeight),
      ],
    );
  }

  Widget _column(List<int> idxs, int which, double maxColHeight) {
    if (idxs.isEmpty) {
      return Expanded(
        child: SizedBox(height: maxColHeight > 0 ? maxColHeight : 1),
      );
    }
    final List<Widget> children = <Widget>[];
    for (int i = 0; i < idxs.length; i++) {
      final int idx = idxs[i];
      final FeedItem item = _cards[idx];
      children.add(
        RepaintBoundary(
          key: ValueKey<String>('feed-${item.title}-$which-$i'),
          child: FeedCard(
            title: item.title,
            author: item.author,
            category: item.category,
            rating: item.rating,
            why: item.why,
            cover: item.cover,
            aspect: item.aspect,
            verdict: item.verdict,
            shelved: item.shelved || _shelved.contains(item.title),
            bridge: _bridge,
            onTap: () => _openBook(item),
          ),
        ),
      );
      if (i < idxs.length - 1) children.add(const SizedBox(height: 12));
    }
    return Expanded(
      child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch, children: children),
    );
  }
}
