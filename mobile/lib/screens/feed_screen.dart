import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/cover_image.dart';
import '../widgets/download_wait.dart';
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
  /// 每批本数（后端上限 30）。24 让一批就够 1.5 屏以上，
  /// 翻页次数减半，也才够「预载阈值 ≈ 1.5 屏」在第一批内就触到。
  static const int _pageSize = 24;

  /// 预载阈值按视口高度算：约 1.5 屏（旧值 500px 在长列表里太早触发）。
  static const double _prefetchScreens = 1.5;

  /// 瀑布流一列的「可见高度」上限（用于算 maxScrollExtent 兜底）。
  static const double _minPrefetch = 480;

  /// 兜底链（老引擎没有 `feed.*` 时）同一方法最多换几轮。
  static const int _maxRounds = 3;

  /// 上次成功同步超过这个秒数（6 小时）就重新同步。
  static const int _syncTtlSecs = 21600;

  /// 上次尝试（含失败）距今超过这个秒数（10 分钟）才允许自动重试，
  /// 避免失败后一直死循环请求。
  static const int _retryMinSecs = 600;

  /// 预热封面时最多预热几本（下一批的前若干本，别一次把整批都拉）。
  static const int _coverWarmCount = 6;

  /// 预热过的封面地址（只记，避免同一批重复发请求）。
  final Set<String> _coverWarm = <String>{};

  /// 当前推荐流会话（`feed.next` 必须带上）。
  String _sessionId = '';

  final List<FeedItem> _cards = <FeedItem>[];
  final List<int> _leftIdx = <int>[];
  final List<int> _rightIdx = <int>[];

  /// 两列累积高度（增量维护，配合 [_applyItems] 里贪心放卡）。
  double _leftHeight = 0;
  double _rightHeight = 0;

  /// 已在书架里的书名，「加入书架」直接显示已完成态。
  final Set<String> _shelved = <String>{};

  bool _loading = true;
  bool _loadingMore = false;

  /// 哪一次 `_loadMore` 占着 [_loadingMore]（收尾时确认不是被新一轮接管了）。
  int _loadingMoreSeq = 0;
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
    _searchCtrl?.dispose();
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
    final double viewport = _scroll.position.viewportDimension;
    // 阈值按视口高度算：剩余距离 < 1.5 屏就预载下一批。
    // 兜底：极矮视口（或测试环境）时保证至少 480px 就触发，
    // 否则长列表底部永远差那几十像素、预载不出来。
    final double prefetch = (viewport * _prefetchScreens)
        .clamp(_minPrefetch, 4000.0);
    final double remaining =
        _scroll.position.maxScrollExtent - _scroll.position.pixels;
    if (remaining < prefetch &&
        !_loadingMore &&
        !_loading &&
        !_exhausted) {
      _loadMore();
      return;
    }
    // 已经到底（剩余距离为 0）：同样要能补下一批，
    // 否则滑到底时列表会停在「没有更多」上，下拉才补。
    if (remaining <= 0 && !_loadingMore && !_loading && !_exhausted) {
      _loadMore();
    }
  }

  Future<void> _resetAndStart({bool shuffle = false}) async {
    final int seq = ++_seq;
    setState(() {
      _loading = true;
      _loadingMore = false;
      _loadingMoreSeq = 0;
      _error = '';
      _exhausted = false;
    });
    _cards.clear();
    _leftIdx.clear();
    _rightIdx.clear();
    _leftHeight = 0;
    _rightHeight = 0;
    _roundsUsed = 0;
    _sessionId = '';
    _shownSections.clear();
    _sections.clear();
    _coverWarm.clear();
    // 新一轮拉取时重置「被过滤」判定，避免上一轮的状态影响这一轮的空态。
    _filteredOut = false;
    await _loadQuota();
    await _ensureSynced(seq, shuffle: shuffle);
    if (seq != _seq || !mounted) return;
    final List<FeedItem> items = await _fetchStart(shuffle: shuffle);
    if (seq != _seq || !mounted) return;
    _applyItems(items);
    _warmCovers(items);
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
  Future<void> _ensureSynced(int seq, {bool shuffle = false}) async {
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
      await _pollSync(seq, shuffle: shuffle);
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
    _pollSync(seq, shuffle: shuffle);
  }

  /// 每 1 秒问一次同步进度，显示在加载圈下面；同步结束后重拉推荐流。
  Future<void> _pollSync(int seq, {bool shuffle = false}) async {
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
          await _resetAndStart(shuffle: shuffle);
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
  /// 这里不带 shuffle：登录回来要的是「把书架标记对上」，不是换一批。
  Future<void> refresh() => _refresh();

  /// 换一批：下拉与右上角按钮都走这里。
  Future<void> shuffleBatch() => _refresh(shuffle: true);

  /// 右上角「换一批」：滚动到顶部后发请求（下拉手势同样从顶部生效）。
  Future<void> _shuffleFromBar() => _refresh(shuffle: true);

  Future<void> _loadMore() async {
    if (_loadingMore || _loading || _exhausted) return;
    final int seq = ++_seq;
    _loadingMoreSeq = seq;
    setState(() => _loadingMore = true);
    try {
      final List<FeedItem> items = await _fetchMore();
      if (!mounted) return;
      // seq 令牌：下拉刷新 / 换一批把 `_seq` 往前推了，这一批就作废，
      // 避免旧批次的卡片盖掉新一轮的内容（串号）。
      if (seq != _seq || !_loadingMore) return;
      _applyItems(items);
      _warmCovers(items);
    } finally {
      // 出错 / 被新一轮接管时也要把「正在加载」放下，否则无限滚动就再也触发不了。
      if (mounted && _loadingMoreSeq == seq && _loadingMore) {
        setState(() => _loadingMore = false);
      }
    }
  }

  /// 预取时给下一批的前几本预热封面：只发网络请求，不 build、不入树。
  void _warmCovers(List<FeedItem> items) {
    int warmed = 0;
    for (final FeedItem item in items) {
      if (warmed >= _coverWarmCount) break;
      final String src = item.cover.trim();
      if (src.isEmpty || !src.startsWith('http')) continue;
      _coverWarm.add(src);
      warmed++;
      CoverImage.prefetchCover(src);
    }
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
      // 贪心均衡：放进较短的一列。列高是增量维护的（见 [cardHeight]），
      // 不再每次 build 全量累加。
      final double h = cardHeight(items[i].aspect);
      final bool toLeft = _leftHeight <= _rightHeight;
      final int idx = start + i;
      if (toLeft) {
        _leftIdx.add(idx);
        _leftHeight += h;
      } else {
        _rightIdx.add(idx);
        _rightHeight += h;
      }
    }
    setState(() {});
  }

  /// 单张卡片的列高（封面 + 文字块 + 间距），与旧版全量累加口径一致。
  static double cardHeight(double aspect) => 1 / aspect + 96;

  /// 下拉手势 = 换一批（同一份逻辑，不区分来源）。
  Future<void> _onPullRefresh() => _refresh(shuffle: true);

  Future<void> _refresh({bool shuffle = false}) async {
    if (_refreshing || _loading) return;
    final int seq = ++_seq;
    setState(() => _refreshing = true);
    try {
      await _resetAndStart(shuffle: shuffle);
    } finally {
      // 不管内部序号有没有被同步轮询改掉，转圈都必须收起来。
      if (mounted) setState(() => _refreshing = false);
    }
  }

  /// 第一批：清掉旧会话，开新会话（下拉刷新 / 首次进入都走这里）。
  ///
  /// [shuffle] 为 true 时带 `shuffle:true`（换一批：后端打乱顺序与起点）。
  Future<List<FeedItem>> _fetchStart({bool shuffle = false}) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      setState(() => _error = '需要 Rust 引擎才能获取推荐');
      return <FeedItem>[];
    }
    try {
      await bridge.call('feed.reset', <String, dynamic>{});
      final Map<String, dynamic> params = <String, dynamic>{
        'count': _pageSize,
      };
      if (shuffle) params['shuffle'] = true;
      final Map<String, dynamic> res = await bridge.call('feed.start', params);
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
            tooltip: _refreshing ? '正在换一批…' : '换一批',
            // 请求中不是「无反馈置灰」：图标换成转圈，同时盖在内容上的
            // 「正在换一批…」提示条一直在（见 _scrimOverlay）。
            onPressed: (_loading || _refreshing) ? null : _shuffleFromBar,
            icon: _refreshing
                ? const SizedBox(
                    width: 20,
                    height: 20,
                    child: CircularProgressIndicator(strokeWidth: 2.2, color: kPrimary),
                  )
                : const Icon(Icons.autorenew_rounded),
          ),
        ],
      ),
      body: _buildBody(),
    );
  }

  Widget _buildBody() {
    return RefreshIndicator(
      onRefresh: _onPullRefresh,
      color: kPrimary,
      displacement: 52,
      child: _refreshing ? _scrimOverlay(_buildBodyInner()) : _buildBodyInner(),
    );
  }

  /// 下拉 / 点右上角按钮「换一批」时盖在内容上面的转圈提示。
  Widget _scrimOverlay(Widget body) {
    return Stack(
      children: <Widget>[
        Positioned.fill(child: body),
        Positioned.fill(
          child: IgnorePointer(
            child: Container(
              color: Colors.white.withValues(alpha: 0.5),
              alignment: Alignment.center,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                children: <Widget>[
                  SizedBox(
                    width: 30,
                    height: 30,
                    child: CircularProgressIndicator(
                        strokeWidth: 2.6, color: kPrimary),
                  ),
                  SizedBox(height: 10),
                  Text(
                    '正在换一批…',
                    style:
                        TextStyle(fontSize: 12.5, color: kMuted, height: 1.4),
                  ),
                ],
              ),
            ),
          ),
        ),
      ],
    );
  }

  Widget _buildBodyInner() {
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
      // 搜索面板出现时，空态改成顶部一行文案，避免撑爆剩余高度。
      return Column(
        children: <Widget>[
          _searchBar(),
          Expanded(child: _showSearchSheet ? _emptyHeadline() : _emptyState()),
          if (_showSearchSheet) _searchSheet(),
        ],
      );
    }
    return Column(
      children: <Widget>[
        _searchBar(),
        Expanded(child: _waterfallScroll()),
        if (_showSearchSheet) _searchSheet(),
      ],
    );
  }

  /// 搜索结果已展开时的极简空态（只留一行提示，给结果面板让高度）。
  Widget _emptyHeadline() {
    return Center(
      child: Text(
        _searchDone ? '搜索结果见下方' : '还没有推荐内容',
        style: TextStyle(fontSize: 13, color: kMuted, height: 1.5),
      ),
    );
  }

  bool get _showSearchSheet =>
      _searchDone || _searchCards.isNotEmpty || _searchError.isNotEmpty;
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
        message: '当前筛选下没有可显示的书，可以在 Z-Library 页关闭「隐藏 CBZ」后重试。',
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

  Widget _sectionHeader(String label) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Text(label,
          style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
    );
  }

  // ------------------------------------------------------- 推荐页搜索（AC9）

  TextEditingController? _searchCtrl;
  bool _searching = false;
  bool _searchDone = false;
  String _searchError = '';
  List<Map<String, dynamic>> _searchCards = const <Map<String, dynamic>>[];
  int _searchHidden = 0;
  final Set<int> _downloading = <int>{};
  int _searchSeq = 0;

  TextEditingController get _searchController {
    _searchCtrl ??= TextEditingController();
    return _searchCtrl!;
  }

  /// 顶部搜索框 + 右侧额度小条（未登录时额度条不显示，搜索框仍在）。
  Widget _searchBar() {
    final Widget? quota = _quotaBarInline();
    final Widget searchBox = Container(
      padding: const EdgeInsets.symmetric(horizontal: 12),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Center(
        child: Row(
        children: <Widget>[
          Icon(Icons.search_rounded, size: 18, color: kMuted),
          const SizedBox(width: 6),
          Expanded(
            child: SizedBox(
              height: 42,
              child: TextField(
                key: const Key('feed-search-field'),
                controller: _searchController,
                textInputAction: TextInputAction.search,
                style: TextStyle(fontSize: 13, color: kInk),
                decoration: InputDecoration(
                  hintText: '搜索书名 / 作者',
                  hintStyle: TextStyle(fontSize: 12.5, color: kMuted),
                  isDense: true,
                  contentPadding: EdgeInsets.zero,
                  border: InputBorder.none,
                ),
                onSubmitted: (_) => _doSearch(),
              ),
            ),
          ),
          if (_searching)
            const SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(strokeWidth: 2, color: kPrimary),
            )
          else
            IconButton(
              key: const Key('feed-search-submit'),
              onPressed: (_searching || _downloading.isNotEmpty) ? null : _doSearch,
              iconSize: 18,
              icon: Icon(Icons.arrow_forward_rounded, color: kPrimary),
            ),
        ],
        ),
      ),
    );
    return Padding(
      padding: const EdgeInsets.fromLTRB(10, 4, 10, 8),
      child: SizedBox(
        height: 44,
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            Expanded(child: searchBox),
            if (quota != null) ...<Widget>[
              const SizedBox(width: 8),
              SizedBox(width: 150, child: quota),
            ],
          ],
        ),
      ),
    );
  }

  /// 搜索框里的额度小条（未登录时额度条不显示，搜索框仍在）。
  Widget? _quotaBarInline() {
    if (_quota.isEmpty) return null;
    final Object? remaining = _quota['remaining'];
    if (remaining is! num) return null;
    final int left = remaining.toInt();
    final Color color = left == 0 ? kDanger : (left <= 2 ? kWarning : kMuted);
    return Container(
      alignment: Alignment.center,
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 6),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Text(
        '今天还剩 $left 本',
        style: TextStyle(fontSize: 11, color: color, fontWeight: FontWeight.w600),
        textAlign: TextAlign.center,
      ),
    );
  }

  Future<void> _doSearch() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final String keyword = _searchController.text.trim();
    if (keyword.isEmpty) {
      _snack('请输入书名或作者');
      return;
    }
    final Map<String, dynamic> status = await bridge.call('zlib.status');
    if (status['ok'] != true || status['configured'] != true) {
      _snack('请先登录 Z-Library，再在推荐页搜索下载');
      return;
    }
    setState(() {
      _searching = true;
      _searchDone = false;
      _searchError = '';
    });
    final int seq = ++_searchSeq;
    final Map<String, dynamic> res =
        await bridge.call('zlib.search', <String, dynamic>{'keyword': keyword});
    if (!mounted || seq != _searchSeq) return;
    setState(() {
      _searching = false;
      if (res['ok'] != true) {
        _searchError = '${res['error'] ?? '搜索失败'}';
        return;
      }
      _searchDone = true;
      final Object? cards = res['cards'];
      _searchCards = cards is List
          ? cards
              .whereType<Map>()
              .map((Map e) => Map<String, dynamic>.from(e))
              .toList()
          : <Map<String, dynamic>>[];
      final Object? hidden = res['hidden'];
      _searchHidden = hidden is num ? hidden.toInt() : 0;
    });
  }

  /// 搜索结果里点「下载」：`download.run` → 轮询 → 加入书架。
  Future<void> _downloadSearchCard(int index) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _downloading.contains(index)) return;
    final Map<String, dynamic> card = _searchCards[index];
    final String title = '${card['title'] ?? ''}'.trim();
    if (title.isEmpty) return;
    setState(() => _downloading.add(index));
    try {
      final Map<String, dynamic> run = await bridge.call(
        'download.run',
        <String, dynamic>{'titles': <String>[title]},
      );
      if (run['ok'] != true) {
        _snack('下载失败：${run['error'] ?? '未知错误'}');
        return;
      }
      final String jobId = '${run['job_id'] ?? ''}';
      if (jobId.isEmpty) {
        _snack('下载失败：引擎没有返回下载任务号');
        return;
      }
      final DownloadPoll poll = await waitDownload(
        bridge,
        jobId: jobId,
        title: title,
        onTick: (String _) {},
        isCancelled: () => !mounted,
      );
      if (!mounted) return;
      if (poll.state != 'done' || !poll.ok) {
        final String why = poll.state == 'timeout'
            ? '下载超时，可稍后在 Z-Library 页查看'
            : '${poll.error ?? '下载失败'}';
        _snack('下载失败：$why');
        return;
      }
      final Map<String, dynamic> result = poll.result ?? const <String, dynamic>{};
      final String ext = '${result['ext'] ?? card['extension'] ?? ''}';
      final String file = '${result['file'] ?? ''}';
      final Map<String, dynamic> added = await addToShelfAfterDownload(
        bridge,
        title: title,
        author: '${card['author'] ?? ''}',
        format: ext,
        filePath: file,
      );
      if (!mounted) return;
      if (added['ok'] == true) {
        _snack('已下载并加入书架：$title');
        setState(() => _searchCards.removeAt(index));
        _shelved.add(title);
      } else {
        _snack('已下载到 $file，但加入书架失败：${added['error'] ?? ''}');
      }
    } catch (e) {
      if (mounted) _snack('下载出错：$e');
    } finally {
      if (mounted) setState(() => _downloading.remove(index));
    }
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  /// 搜索结果底部面板：书名 / 作者 / 评分 / 格式，每条带「下载」。
  Widget _searchSheet() {
    if (!_searchDone && _searchCards.isEmpty && _searchError.isEmpty) return const SizedBox.shrink();
    return Container(
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
        border: Border(
          top: BorderSide(color: kLine),
        ),
      ),
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: <Widget>[
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 10, 14, 6),
            child: Row(
              children: <Widget>[
                Expanded(
                  child: Text(
                    '搜索结果（${_searchCards.length}）',
                    style: TextStyle(fontSize: 12.5, color: kMuted, letterSpacing: 1),
                  ),
                ),
                TextButton(
                  onPressed: () => setState(() {
                    _searchDone = false;
                    _searchCards = const <Map<String, dynamic>>[];
                    _searchError = '';
                  }),
                  child: const Text('收起'),
                ),
              ],
            ),
          ),
          if (_searchError.isNotEmpty)
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 0, 14, 8),
              child: Text(_searchError,
                  style: TextStyle(fontSize: 12, color: kDanger, height: 1.4)),
            ),
          if (_searchHidden > 0)
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 0, 14, 6),
              child: Text('已隐藏 $_searchHidden 本（CBZ 等被过滤）',
                  style: TextStyle(fontSize: 11, color: kMuted)),
            ),
          if (_searchCards.isEmpty && _searchError.isEmpty && _searchDone)
            Padding(
              padding: const EdgeInsets.fromLTRB(14, 0, 14, 10),
              child: Text('没有找到相关书籍，换一个关键词试试。',
                  style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
            ),
          Flexible(
            child: SizedBox(
              height: 260,
              child: ListView.builder(
                padding: const EdgeInsets.fromLTRB(10, 0, 10, 12),
                itemCount: _searchCards.length,
                itemBuilder: (BuildContext context, int index) =>
                    _searchCardRow(index),
              ),
            ),
          ),
        ],
      ),
    );
  }

  Widget _searchCardRow(int index) {
    final Map<String, dynamic> card = _searchCards[index];
    final String title = '${card['title'] ?? ''}'.trim();
    final String author = '${card['author'] ?? ''}'.trim();
    final double? rating = card['rating'] is num ? (card['rating'] as num).toDouble() : null;
    final String ext = '${card['extension'] ?? ''}'.trim();
    final String sub = <String>[
      if (author.isNotEmpty) author,
      if (rating != null && rating > 0) '评分 ${rating.toStringAsFixed(1)}',
      if (ext.isNotEmpty) ext.toUpperCase(),
    ].where((String s) => s.isNotEmpty).join(' · ');
    final bool busy = _downloading.contains(index);
    return Container(
      key: ValueKey<String>('feed-search-card-$index'),
      margin: const EdgeInsets.only(bottom: 8),
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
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
                Text(title.isEmpty ? '未命名' : title,
                    style: TextStyle(fontSize: 13, color: kInk, fontWeight: FontWeight.w600)),
                if (sub.isNotEmpty)
                  Text(sub, style: TextStyle(fontSize: 11, color: kMuted, height: 1.4)),
              ],
            ),
          ),
          const SizedBox(width: 8),
          OutlinedButton(
            key: ValueKey<String>('feed-search-download-$index'),
            onPressed: busy ? null : () => _downloadSearchCard(index),
            style: OutlinedButton.styleFrom(
              foregroundColor: kPrimary,
              side: BorderSide(color: kLine),
              padding: const EdgeInsets.symmetric(horizontal: 12),
              minimumSize: const Size(0, 30),
            ),
            child: busy
                ? const SizedBox(
                    width: 14,
                    height: 14,
                    child: CircularProgressIndicator(strokeWidth: 2, color: kPrimary),
                  )
                : const Text('下载'),
          ),
        ],
      ),
    );
  }

  /// 有卡片时的滚动体：顶部搜索/额度条 + 两列瀑布流 + 到底提示。
  ///
  /// 瀑布流是两列 `SliverList`（`SliverChildBuilderDelegate`），
  /// 离屏卡片不 build；`RepaintBoundary` key 保持与旧版一致。
  Widget _waterfallScroll() {
    final double maxColHeight = math.max(_leftHeight, _rightHeight);
    final List<Widget> head = <Widget>[
      for (final String label in _sections) _sectionHeader(label),
    ];
    return CustomScrollView(
      controller: _scroll,
      physics: const AlwaysScrollableScrollPhysics(),
      slivers: <Widget>[
        SliverPadding(
          padding: const EdgeInsets.fromLTRB(10, 6, 10, 10),
          sliver: SliverToBoxAdapter(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                ...head,
                Row(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Expanded(
                      child: _waterfallColumn(0, maxColHeight),
                    ),
                    const SizedBox(width: 10),
                    Expanded(
                      child: _waterfallColumn(1, maxColHeight),
                    ),
                  ],
                ),
              ],
            ),
          ),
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
    );
  }

  /// 一列瀑布流：列内卡片按贪心顺序竖排，离屏不 build。
  Widget _waterfallColumn(int which, double maxColHeight) {
    final List<int> idxs = which == 0 ? _leftIdx : _rightIdx;
    if (idxs.isEmpty) {
      return SizedBox(height: maxColHeight > 0 ? maxColHeight : 1);
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        for (int i = 0; i < idxs.length; i++) ...<Widget>[
          _cardTile(idxs[i], which, i),
          if (i < idxs.length - 1) const SizedBox(height: 12),
        ],
      ],
    );
  }

  Widget _cardTile(int idx, int which, int position) {
    final FeedItem item = _cards[idx];
    return RepaintBoundary(
      key: ValueKey<String>('feed-${item.title}-$which-$position'),
      child: FeedCard(
        title: item.title,
        author: item.author,
        category: item.category,
        rating: item.rating,
        ratingSource: item.ratingSource,
        why: item.why,
        cover: item.cover,
        aspect: item.aspect,
        sourceLabel: item.sourceLabel,
        verdict: item.verdict,
        shelved: item.shelved || _shelved.contains(item.title),
        bridge: _bridge,
        onTap: () => _openBook(item),
      ),
    );
  }
}
