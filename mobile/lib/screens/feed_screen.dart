import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/empty_state.dart';
import '../widgets/feed_card.dart';
import 'book_detail_screen.dart';
import 'zlib_screen.dart';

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
  State<FeedScreen> createState() => FeedScreenState();
}

class FeedScreenState extends State<FeedScreen> {
  static const int _pageSize = 12;
  static const double _prefetchDistance = 500;

  /// 兜底链（老引擎没有 `feed.*` 时）同一方法最多换几轮。
  static const int _maxRounds = 3;

  /// 上次成功同步超过这个秒数（6 小时）就重新同步。
  static const int _syncTtlSecs = 21600;

  /// 上次尝试（含失败）距今超过这个秒数（10 分钟）才允许自动重试，
  /// 避免失败后一直死循环请求。
  static const int _retryMinSecs = 600;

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

  /// 今日 Z-Library 下载额度（未登录 / 取不到时为 null，不显示额度条）。
  Map<String, dynamic> _quota = const <String, dynamic>{};

  /// 已显示过的段落标题（换段落时再显示一次）。
  final Set<String> _shownSections = <String>{};

  /// 当前可见的段落小标题，倒序插入：最新的在最上面。
  final List<String> _sections = <String>[];

  /// 是否同步过一次数据（同步失败也算尝试过）。
  bool _hasSyncedOnce = false;

  /// 本轮是否出现过「整页都被过滤」的批次（用于空态文案）。
  bool _filteredOut = false;

  bool _syncing = false;
  String _syncStep = '';
  bool _polling = false;
  bool _disposed = false;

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
    _disposed = true;
    if (_polling) _stopSyncPolling();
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
    _shownSections.clear();
    _sections.clear();
    // 新一轮拉取时重置「被过滤」判定，避免上一轮的状态影响这一轮的空态。
    _filteredOut = false;
    await _loadQuota();
    await _ensureSynced(seq);
    if (seq != _seq || !mounted) return;
    final List<FeedItem> items = await _fetchStart();
    if (seq != _seq || !mounted) return;
    _applyItems(items);
    setState(() => _loading = false);
  }

  /// 今日下载额度（列表顶部那一行）：未登录 / 取不到时不显示。
  Future<void> _loadQuota() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('zlib.status');
      if (!mounted) return;
      final Object? quota = res['ok'] == true ? res['quota'] : null;
      setState(() {
        _quota = quota is Map ? Map<String, dynamic>.from(quota) : <String, dynamic>{};
      });
    } catch (_) {
      // 额度取不到不影响推荐列表。
    }
  }

  /// 进入推荐页前，看要不要先同步一次 Z-Library 数据。
  ///
  /// 判断口径（方案 §7.3）：正在同步中直接显示进度；
  /// 上次成功距今超过 6 小时、且距上次尝试超过 10 分钟，才重新同步
  /// （失败后 10 分钟内不自动重试，避免死循环）。
  Future<void> _ensureSynced(int seq) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    Map<String, dynamic> status;
    try {
      status = await bridge.call('zlib.sync_status');
    } catch (_) {
      // 老引擎没有 sync_status：照旧直接拉推荐流。
      return;
    }
    if (seq != _seq || !mounted) return;
    if (status['ok'] != true) return;
    final bool syncing = status['syncing'] == true;
    if (syncing) {
      await _pollSync(seq);
      return;
    }
    final Object? age = status['age_secs'];
    final Object? attemptAge = status['attempt_age_secs'];
    final bool stale = age is! num || age.toDouble() > _syncTtlSecs;
    final bool retryable =
        attemptAge is! num || attemptAge.toDouble() > _retryMinSecs;
    if (!(stale && retryable)) return;
    _hasSyncedOnce = true;
    Map<String, dynamic> sync;
    try {
      sync = await bridge.call(
        'zlib.sync',
        <String, dynamic>{'trigger': 'feed', 'force': false},
      );
    } catch (_) {
      // 同步入口不可用时不阻塞列表。
      return;
    }
    if (sync['ok'] != true) {
      // 同步入口本身失败：把原因留在错误位，空态里显示。
      if (seq == _seq && mounted) {
        setState(() => _error = '${sync['error'] ?? '同步失败'}');
      }
      return;
    }
    _pollSync(seq);
  }

  /// 每 1 秒问一次同步进度，显示在加载圈下面；同步结束后重拉推荐流。
  Future<void> _pollSync(int seq) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    _polling = true;
    setState(() {
      _syncing = true;
      _syncStep = '正在同步 Z-Library 数据…';
    });
    int idleRounds = 0;
    while (mounted && seq == _seq) {
      Map<String, dynamic> status;
      try {
        status = await bridge.call('zlib.sync_status');
      } catch (_) {
        return;
      }
      if (!mounted || seq != _seq) return;
      if (status['ok'] != true) {
        // 引擎不认 sync_status（老版本）：不再轮询，直接去拉推荐流。
        _stopSyncPolling();
        return;
      }
      final bool syncing = status['syncing'] == true;
      final Object? failed = status['failed'];
      final List<String> failedText = failed is List
          ? failed.whereType<String>().toList()
          : <String>[];
      final String step = '${status['step'] ?? ''}'.trim();
      final Object? lastAt = status['last_at'];
      final bool lastAtPos = lastAt is num && lastAt.toDouble() > 0;
      setState(() {
        _syncing = syncing;
        if (step.isNotEmpty) _syncStep = step;
      });
      if (!syncing && (status['sync_done'] == true || lastAtPos || failedText.isNotEmpty)) {
        _stopSyncPolling();
        if (failedText.isEmpty) {
          await _resetAndStart();
        }
        return;
      }
      // 同步还没开始（引擎在排队）：隔一会儿再问，最多问几次，避免一直转圈。
      if (!syncing) {
        idleRounds++;
        if (idleRounds >= 5) {
          _stopSyncPolling();
          return;
        }
      }
      try {
        await Future<void>.delayed(const Duration(seconds: 1));
      } catch (_) {
        return;
      }
      if (_disposed) return;
    }
    if (seq == _seq) _stopSyncPolling();
  }

  void _stopSyncPolling() {
    _polling = false;
    if (_syncing) {
      setState(() {
        _syncing = false;
        _syncStep = '';
      });
    }
  }

  /// 登录 / 同步结束后重拉一次推荐流（外部通过 `_feedKey.currentState?.refresh()` 调）。
  Future<void> refresh() => _refresh();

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
    final String phase = '${res['phase'] ?? ''}'.trim();
    if (phase.isNotEmpty) _addSectionLabel(phase);
    for (final Object? raw in books) {
      if (raw is! Map) continue;
      final Map<String, dynamic> json = Map<String, dynamic>.from(raw);
      final String title = feedTextOf(json['title']);
      if (title.isEmpty) continue;
      final FeedItem item = feedItemFromJson(json, bridge: _bridge);
      // 封面为空时补设计封面（covers.design 返回 data URI）。
      items.add(item);
    }
    // 引擎可能整批都按 18+ / CBZ 过滤掉（`hidden` 计数）：据此给「被过滤」空态。
    final Object? hidden = res['hidden'];
    if (items.isEmpty && hidden is num && hidden.toInt() > 0) _filteredOut = true;
    return items;
  }

  /// 段落标题：同一批只记一次，换段落时再出现一次。
  void _addSectionLabel(String phase) {
    final String label = sectionLabelOf(phase);
    if (label.isEmpty) return;
    _shownSections.add(phase);
    _sections.insert(0, label);
  }

  /// 推荐流阶段 → 段落小标题（方案 §8.1）。
  static String sectionLabelOf(String phase) {
    switch (phase) {
      case 'online':
        return 'Z-Library 首页推荐';
      case 'today':
        return '为你推荐';
      case 'catalog':
        return '书库';
      case 'downloads':
        return '下载记录';
      default:
        return '';
    }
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
    if (_syncing && _cards.isEmpty) {
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            const SizedBox(height: 14),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 28),
              child: Text(
                _syncStep.isEmpty
                    ? '正在同步 Z-Library 数据，请稍后…'
                    : _syncStep,
                textAlign: TextAlign.center,
                style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.5),
              ),
            ),
          ],
        ),
      );
    }
    if (_loading && _cards.isEmpty) {
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            if (_syncStep.isNotEmpty) ...<Widget>[
              const SizedBox(height: 14),
              Padding(
                padding: const EdgeInsets.symmetric(horizontal: 28),
                child: Text(_syncStep,
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.5)),
              ),
            ],
          ],
        ),
      );
    }
    if (_cards.isEmpty) {
      return _emptyState();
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

  /// 空状态矩阵（方案 §10.1）：按现状给文案与按钮，不新增 kind。
  Widget _emptyState() {
    if (_error.isNotEmpty) {
      // 请求失败：直接给错误原因 + 重试。
      return EmptyState(
        kind: EmptyStateKind.failed,
        message: _error,
        onRetry: _refresh,
      );
    }
    if (_filteredOut) {
      // 同步过但整批都被过滤掉：给筛选说明。
      return EmptyState(
        kind: EmptyStateKind.filtered,
        message: '当前筛选下没有可显示的书，可以在 Z-Library 页关闭「隐藏 18+」或「隐藏 CBZ」。',
        onRetry: _refresh,
      );
    }
    if (!_hasSyncedOnce) {
      // 没卡片、没同步过、没登录：先给「去登录」，也保留重试。
      return EmptyState(
        kind: EmptyStateKind.emptyShelf,
        title: '还没有推荐内容',
        message: '先去登录 Z-Library，或下拉刷新获取公开推荐。',
        onRetry: _refresh,
        actions: <EmptyStateAction>[
          EmptyStateAction.icon(
            label: '去登录',
            icon: Icons.login_rounded,
            filled: true,
            onPressed: _openZlibLogin,
          ),
        ],
      );
    }
    // 同步过、没被过滤，但确实一本文也没有。
    return EmptyState(
      kind: EmptyStateKind.filtered,
      message: '同步完成，但书库和下载记录里还没有可推荐的书，可以先去 Z-Library 下载几本。',
      onRetry: _refresh,
    );
  }

  /// 「去登录」：跳到 Z-Library 页登录，回来自动重拉推荐流。
  Future<void> _openZlibLogin() async {
    await Navigator.of(context).push(
      MaterialPageRoute<void>(
        builder: (BuildContext context) => ZlibraryScreen(
          bridge: widget.bridge,
          onLoggedIn: () {
            if (mounted) _resetAndStart();
          },
        ),
      ),
    );
  }

  /// 顶部额度条：未登录（quota 为空）不显示。
  Widget? _quotaBar() {
    if (_quota.isEmpty) return null;
    final Object? remaining = _quota['remaining'];
    if (remaining is! num) return null;
    final int left = remaining.toInt();
    final Color color = left == 0 ? kDanger : (left <= 2 ? kWarning : kMuted);
    return Container(
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text('今天还剩 $left 本下载额度',
              style: TextStyle(fontSize: 12.5, color: color, fontWeight: FontWeight.w600)),
          if (left > 0 && left <= 2)
            const Text('额度快用完了，挑最想看的',
                style: TextStyle(fontSize: 11, color: kWarning, height: 1.4)),
        ],
      ),
    );
  }

  Widget _sectionHeader(String label) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Text(label,
          style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
    );
  }

  /// 两列错落瀑布流。
  Widget _waterfall() {
    final double maxColHeight = math.max(_columnHeight(0), _columnHeight(1));
    final List<Widget> head = <Widget>[
      if (_quotaBar() != null) _quotaBar()!,
      for (final String label in _sections) _sectionHeader(label),
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        ...head,
        Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            _column(_leftIdx, 0, maxColHeight),
            const SizedBox(width: 10),
            _column(_rightIdx, 1, maxColHeight),
          ],
        ),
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
            sourceLabel: item.sourceLabel,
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
