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

/// 推荐图书（手机端，v3.5 栏目化）。
///
/// - 六个独立栏目（`today` / `zrec` / `douban` / `complete` / `catalog` / `downloads`），
///   每栏自带标题行（标题 + 副标题 + 只刷本栏的刷新图标）与本栏两列瀑布流，
///   栏与栏之间互不影响：某栏失败只影响这一栏，空栏直接隐藏；
/// - 每栏底部有显式「加载更多」，滚到距栏底 1.5 屏时也会自动加载；
///   顶部下拉 / 右上角「换一批」= 所有栏目 `shuffle:true` 重取第一页；
/// - 数据源：`feed.start`（返回 `columns` + 第一栏第一页）与 `feed.column`
///   （按 `cursor` 取该栏一页）；老引擎没有 `columns` 时退回单栏 `feed.next` 渲染；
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

/// 一个栏目（`feed.start` 返回的 `columns` 里的一条）。
class _FeedColumn {
  _FeedColumn(this.id, this.title, this.subtitle) : key = GlobalKey();

  final String id;
  final String title;
  final String subtitle;

  /// 栏内瀑布流的 key：预载时用它找栏底在屏幕里的位置（离屏栏拿不到就跳过）。
  final GlobalKey key;

  /// 本栏的卡片（已经跨栏去重）。
  final List<FeedItem> items = <FeedItem>[];

  /// 两列瀑布流的卡片索引（贪心放进较短的一列，列内卡片数可以不同）。
  final List<int> leftIdx = <int>[];
  final List<int> rightIdx = <int>[];

  /// 两列累积高度（增量维护，配合 [FeedScreenState.cardHeight]）。
  double leftHeight = 0;
  double rightHeight = 0;

  /// 本栏下一页的游标（空 = 该栏第一页）。
  String cursor = '';

  bool hasMore = true;

  /// 本栏正在加载（第一页与「加载更多」共用）。
  bool loading = false;

  /// 本栏已经发起过几轮请求（后一轮接管后，早一轮的结果不再覆盖）。
  int loadingSeq = 0;

  /// 本栏自己的失败原因（不为空时本栏标题行下方显示）。
  String error = '';

  /// 本栏正在后台准备数据（豆瓣池冷启动等），稍后自动重取。
  bool warming = false;

  double get maxColumnHeight => math.max(leftHeight, rightHeight);

  /// 跨栏去重 + 按列高贪心分列，返回实际追加的卡片数。
  int append(List<FeedItem> incoming) {
    final List<FeedItem> fresh = appendUniqueFeedItems(items, incoming);
    if (fresh.isEmpty) return 0;
    final int start = items.length;
    items.addAll(fresh);
    for (int i = 0; i < fresh.length; i++) {
      final double h = FeedScreenState.cardHeight(fresh[i].aspect);
      final int idx = start + i;
      if (leftHeight <= rightHeight) {
        leftIdx.add(idx);
        leftHeight += h;
      } else {
        rightIdx.add(idx);
        rightHeight += h;
      }
    }
    return fresh.length;
  }

  void reset() {
    items.clear();
    leftIdx.clear();
    rightIdx.clear();
    leftHeight = 0;
    rightHeight = 0;
    cursor = '';
    hasMore = true;
    loading = false;
    loadingSeq = 0;
    error = '';
    warming = false;
  }
}

class FeedScreen extends StatefulWidget {
  const FeedScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<FeedScreen> createState() => FeedScreenState();
}

class FeedScreenState extends State<FeedScreen> with WidgetsBindingObserver {
  /// 每批本数（后端上限 30）。24 让一批就够 1.5 屏以上，
  /// 翻页次数减半，也才够「预载阈值 ≈ 1.5 屏」在第一批内就触到。
  static const int _pageSize = 24;

  /// 预载阈值按视口高度算：约 1.5 屏（旧值 500px 在长列表里太早触发）。
  static const double _prefetchScreens = 1.5;

  /// 预载过一次后，用户要再往下滑多少才允许下一次预载。
  ///
  /// 不设这个闸的话，短列表会在首屏就把后面所有页取完
  /// （每取一页列表变长，`remaining` 始终小于阈值，滚动回调反复触发），
  /// 栏底的「加载更多」按钮永远轮不到点。
  static const double _prefetchAgainDelta = 60;

  /// 上一次预载触发时的滚动位置（见 [_prefetchAgainDelta]）。
  double _lastPrefetchPixels = -1;

  /// 某栏正在后台准备数据时的自动重取定时器（页面销毁要取消）。
  Timer? _warmingRetry;

  /// 兜底链（老引擎没有 `feed.*` 时）同一方法最多换几轮。
  static const int _maxRounds = 3;

  /// 上次成功同步超过这个秒数（6 小时）就重新同步。
  static const int _syncTtlSecs = 21600;

  /// 上次尝试（含失败）距今超过这个秒数（10 分钟）才允许自动重试，
  /// 避免失败后一直死循环请求。
  static const int _retryMinSecs = 600;

  /// 预热封面时最多预热几本（下一批的前若干本，别一次把整批都拉）。
  static const int _coverWarmCount = 6;

  /// v3.14：后台同步最多让界面等这么久，超时后先显示本地已有推荐（同步继续在后台跑）。
  static const int _syncPollDeadlineSecs = 20;

  /// v3.14：同一时间只允许一个额度请求在飞（点多次推荐 / 多次切回前台不叠加）。
  Future<void>? _quotaInflight;

  /// v3.14：后台同步成功后，如果首屏已经先画出来了，自动再拉一次新数据。
  bool _pendingReloadAfterSync = false;

  /// 首屏自动取几栏的第一页（多了让用户滑到底自己加载，避免一次打满请求）。
  static const int _initialColumns = 2;

  /// 预热过的封面地址（只记，避免同一批重复发请求）。
  final Set<String> _coverWarm = <String>{};

  /// 当前推荐流会话（`feed.column` / `feed.next` 必须带上）。
  String _sessionId = '';

  /// 栏目表（`feed.start` 的 `columns`）。键 = 栏目 id，值 = 该栏状态。
  final Map<String, _FeedColumn> _columns = <String, _FeedColumn>{};

  /// 栏目的显示顺序（与 [columns] 的顺序一致）。
  final List<String> _columnOrder = <String>[];

  /// 当前选中的栏目（横向二级类目只显示这一栏的内容）。
  String _activeColumnId = '';

  /// 引擎返回了 `columns` 就走栏目化；没有（老后端）就退回单栏瀑布流。
  bool _columnMode = false;

  /// 老后端退回路径下的单栏卡片与两列索引。
  final List<FeedItem> _legacyCards = <FeedItem>[];
  final List<int> _legacyLeftIdx = <int>[];
  final List<int> _legacyRightIdx = <int>[];
  double _legacyLeftHeight = 0;
  double _legacyRightHeight = 0;

  /// `feed.start` 带回的第一页卡片（首屏预热封面用）。
  List<FeedItem> _startItems = const <FeedItem>[];

  /// 已在书架里的书名，「加入书架」直接显示已完成态。
  final Set<String> _shelved = <String>{};

  bool _loading = true;

  /// 老后端退回路径下的加载态（栏目模式各栏自带 loading）。
  bool _legacyLoadingMore = false;

  /// 哪一次「加载更多」占着加载位（收尾时确认不是被新一轮接管了）。
  int _loadingMoreSeq = 0;
  bool _refreshing = false;
  bool _exhausted = true;
  int _roundsUsed = 0;
  String _error = '';

  /// 今日 Z-Library 下载额度（未登录 / 取不到时为 null，不显示额度条）。
  Map<String, dynamic> _quota = const <String, dynamic>{};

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
    WidgetsBinding.instance.addObserver(this);
    _scroll.addListener(_onScroll);
    _loadShelvedTitles();
    _resetAndStart();
  }

  /// 回到前台（或重新打开 App）时刷新一次额度。
  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.resumed) _loadQuota();
  }

  /// 切到推荐页 / 打开 App 时由外层调用：刷新一次剩余额度。
  void refreshQuota() {
    _loadQuota();
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _disposed = true;
    _warmingRetry?.cancel();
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
    // 阈值按视口高度算：剩余距离 < 1.5 屏就预载。
    final double prefetch = viewport * _prefetchScreens;
    final double remaining =
        _scroll.position.maxScrollExtent - _scroll.position.pixels;
    if (remaining >= prefetch) return;
    // 预载过一次后，要等用户真的又往下滑一点（新卡片把列表撑长不算），
    // 否则短列表会在首屏就把后面所有页取完，栏底「加载更多」永远点不到。
    final double pixels = _scroll.position.pixels;
    if (pixels < _lastPrefetchPixels + _prefetchAgainDelta) return;
    _lastPrefetchPixels = pixels;
    if (_columnMode) {
      // 栏目化：只给当前选中的栏目续下一批（其它栏目点标签时再加载）。
      if (_activeColumnId.isNotEmpty) _loadColumn(_activeColumnId);
      return;
    }
    // 老后端退回路径：单栏无限滚动。
    if (!_legacyLoadingMore && !_loading && !_exhausted) _loadMore();
  }

  /// 顶部下拉 / 右上角「换一批」：所有栏目一起 `shuffle:true` 重取第一页。
  ///
  /// 先清掉本轮的栏状态（标题行先消失，栏数据回来时再按新顺序长出来），
  /// 这样引擎回几条栏、顺序怎么变，界面都不会残留上一轮的卡片。
  Future<void> _resetAndStart({bool shuffle = false}) async {
    final int seq = ++_seq;
    setState(() {
      _loading = true;
      _legacyLoadingMore = false;
      _loadingMoreSeq = 0;
      _error = '';
      _exhausted = false;
    });
    _clearColumns();
    _roundsUsed = 0;
    _sessionId = '';
    _coverWarm.clear();
    // 新一轮拉取时重置「被过滤」判定，避免上一轮的状态影响这一轮的空态。
    _filteredOut = false;
    try {
      // v3.14（修 v3.11 回归）：首屏不再等联网额度，也不让额度请求排在 feed.start 前面。
      // Rust 引擎调用是单线程排队的：先把同步状态问完、再取推荐，最后才发额度请求。
      await _ensureSynced(seq, shuffle: shuffle);
      if (seq != _seq || !mounted) return;
      final Map<String, dynamic> res = await _fetchStart(shuffle: shuffle);
      if (seq != _seq || !mounted) return;
      _applyStart(res);
      _warmCovers(_startItems);
      final Future<void> quota = _loadQuota();
      if (shuffle) {
        // 下拉刷新 / 换一批：额度也刷新完再收圈（v3.11 AC4）。
        await quota;
      } else {
        unawaited(quota);
      }
    } catch (e) {
      if (seq == _seq && mounted) {
        setState(() => _error = '加载推荐失败：$e');
      }
    } finally {
      if (seq == _seq && mounted) {
        setState(() => _loading = false);
        if (_pendingReloadAfterSync) {
          _pendingReloadAfterSync = false;
          unawaited(_refresh());
        }
      }
    }
  }

  void _clearColumns() {
    _legacyCards.clear();
    _legacyLeftIdx.clear();
    _legacyRightIdx.clear();
    _legacyLeftHeight = 0;
    _legacyRightHeight = 0;
  }

  /// v3.10 AC1：下拉 / 换一批期间**不**清掉 `_columns` / `_columnOrder`。
  ///
  /// 以前在这里立刻清空 → 到 `feed.start` 回包之间，`_hasNoCards` 为真，
  /// 正中圈与 `RefreshIndicator` 的圈在同一帧一起出现（「两个转圈」）。
  /// 现在改到 [_applyStart] 拿到新栏目表之后再清，刷新过程中短暂看到旧卡片。
  void _dropColumns() {
    _columns.clear();
    _columnOrder.clear();
    _activeColumnId = '';
  }

  /// 今日下载额度（右侧浮条）：未登录 / 取不到时不显示。
  ///
  /// v3.7 AC3：先读本地缓存秒出，再联网刷新一次（`zlib.quota`），
  /// 刷新失败就保留缓存值，不影响推荐列表。
  Future<void> _loadQuota() {
    final Future<void>? inflight = _quotaInflight;
    if (inflight != null) return inflight;
    final Future<void> task = _loadQuotaNow();
    _quotaInflight = task;
    void clear() {
      if (identical(_quotaInflight, task)) _quotaInflight = null;
    }
    task.then((_) => clear(), onError: (Object _) => clear());
    return task;
  }

  Future<void> _loadQuotaNow() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    // v3.10 AC6：两个额度请求并行发（以前串行 await，下拉刷新要白等两个往返）。
    // v3.14：额度是浮条上的非关键信息，最多等 5 秒；超时先不显示，别把刷新圈一直吊着。
    const Duration limit = Duration(seconds: 5);
    const Map<String, dynamic> failed = <String, dynamic>{'ok': false};
    final Future<Map<String, dynamic>> statusCall = bridge
        .call('zlib.status')
        .timeout(limit, onTimeout: () => failed)
        .catchError((Object _) => failed);
    final Future<Map<String, dynamic>> quotaCall = bridge
        .call('zlib.quota')
        .timeout(limit, onTimeout: () => failed)
        .catchError((Object _) => failed);
    final Map<String, dynamic> status = await statusCall;
    final Map<String, dynamic> quota = await quotaCall;
    if (!mounted) return;
    final Object? quotaObj = status['ok'] == true ? status['quota'] : null;
    if (quotaObj is Map) {
      setState(() {
        _quota = Map<String, dynamic>.from(quotaObj);
      });
    }
    if (quota['ok'] == true && quota['remaining'] is num) {
      setState(() {
        _quota = Map<String, dynamic>.from(quota);
      });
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
      // v3.14：已经在同步 → 放后台盯着，不挡首屏（本地已有推荐先出来）。
      final int attempt = (status['attempt'] as num?)?.toInt() ?? 0;
      unawaited(_trackSync(seq, attempt: attempt, shuffle: shuffle));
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
    if (sync['syncing'] != true) return; // skipped / 已完成
    final int attempt = (sync['attempt'] as num?)?.toInt() ?? 0;
    unawaited(_trackSync(seq, attempt: attempt, shuffle: shuffle));
  }

  /// v3.14：盯着后台同步（不挡首屏）。
  ///
  /// 结束判定只看「我发起的那一轮」（`attempt` 序号）是否结束——不再拿上次残留在数据库里的
  /// `sync_done / last_at` 猜；并且加了总时限 [_syncPollDeadlineSecs]，到点就停，
  /// 本地推荐先显示，同步继续在后台跑。成功结束后如首屏已经画出来，会自动再拉一次新数据。
  Future<bool> _trackSync(int seq, {required int attempt, bool shuffle = false}) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return false;
    _polling = true;
    if (mounted) {
      setState(() {
        _syncing = true;
        _syncStep = '正在同步 Z-Library 数据…';
      });
    }
    int waitedSeconds = 0;
    int idleRounds = 0;
    try {
      while (mounted && seq == _seq && !_disposed) {
        Map<String, dynamic> status;
        try {
          status = await bridge.call('zlib.sync_status');
        } catch (_) {
          return false;
        }
        if (!mounted || seq != _seq) return false;
        if (status['ok'] != true) return false; // 老引擎不认 sync_status
        final bool syncing = status['syncing'] == true;
        final Object? failed = status['failed'];
        final List<String> failedText = failed is List
            ? failed.whereType<String>().toList()
            : <String>[];
        final String step = '${status['step'] ?? ''}'.trim();
        final Object? lastAt = status['last_at'];
        final bool lastAtPos = lastAt is num && lastAt.toDouble() > 0;
        final bool hasAttempt = status.containsKey('finished_attempt');
        final int finished = (status['finished_attempt'] as num?)?.toInt() ?? 0;
        final int current = (status['attempt'] as num?)?.toInt() ?? 0;
        if (mounted && seq == _seq) {
          setState(() {
            _syncing = syncing;
            if (step.isNotEmpty) _syncStep = step;
          });
        }
        final bool doneByAttempt =
            attempt > 0 && hasAttempt && finished >= attempt && !syncing;
        // 兼容没有 attempt 字段的老引擎/测试假数据：沿用旧判定。
        final bool doneLegacy = attempt == 0 &&
            !syncing &&
            (status['sync_done'] == true || lastAtPos || failedText.isNotEmpty);
        if (doneByAttempt || doneLegacy) {
          final bool ok = failedText.isEmpty;
          // 只有带 attempt 序号的新引擎才自动重拉：老引擎/假数据没有序号，重拉会再次进入同一判定造成循环。
          if (ok && attempt > 0) {
            if (!_loading && !_refreshing && mounted && seq == _seq) {
              // 首屏已经画出来了：同步完成后再拉一次新推荐（只触发一次，不递归等同步）。
              _pendingReloadAfterSync = false;
              unawaited(_refresh());
            } else {
              _pendingReloadAfterSync = true;
            }
          }
          return ok;
        }
        // 同步还没真正开始（在排队）：最多问 5 次。
        if (!syncing) {
          idleRounds++;
          if (idleRounds >= 5 || (attempt > 0 && current == 0)) return false;
        }
        if (waitedSeconds >= _syncPollDeadlineSecs) {
          // 到点了还在同步：界面不再等，本地推荐照常显示。
          return false;
        }
        waitedSeconds++;
        try {
          await Future<void>.delayed(const Duration(seconds: 1));
        } catch (_) {
          return false;
        }
      }
      return false;
    } finally {
      if (seq == _seq && mounted) _stopSyncPolling();
      _polling = false;
    }
  }

  void _stopSyncPolling() {
    _polling = false;
    if (_syncing) {
      _syncing = false;
      _syncStep = '';
      if (mounted) {
        setState(() {});
      }
    }
  }

  /// 登录 / 同步结束后重拉一次推荐流（外部通过 `_feedKey.currentState?.refresh()` 调）。
  /// 这里不带 shuffle：登录回来要的是「把书架标记对上」，不是换一批。
  Future<void> refresh() => _refresh();

  /// v3.11 AC1：书架「去搜书」跳到推荐页后，填书名并直接开始搜索。
  Future<void> startSearch(String query) async {
    _searchController.text = query;
    await _doSearch();
  }

  /// 换一批：下拉与右上角按钮都走这里。
  Future<void> shuffleBatch() => _refresh(shuffle: true);

  /// 右上角「换一批」：滚动到顶部后发请求（下拉手势同样从顶部生效）。
  Future<void> _shuffleFromBar() => _refresh(shuffle: true);

  /// 载入某栏一页（首屏的自动预载、栏底「加载更多」按钮都走这里）。
  ///
  /// 每栏自带 loading / error：一栏失败只影响这一栏，别的栏照常显示与加载。
  /// 注意这里**不**推全局 `_seq`——各栏是并发取的，推了会把别的栏的结果作废；
  /// 只用 `_seq` 判断「是不是新一轮刷新开始了」，并让本栏记住自己的这一轮。
  Future<void> _loadColumn(String columnId, {bool shuffle = false}) async {
    final _FeedColumn? column = _columns[columnId];
    // 只按本栏自己的 loading 挡：首屏 `feed.start` 还在返回时（`_loading` 为真），
    // 其它栏的第一页也要能取，否则首屏永远只有 `today` 一栏。
    if (column == null || column.loading) return;
    // v3.11 AC4：栏头「刷新本栏」也顺带联网刷新一次额度。
    if (shuffle) unawaited(_loadQuota());
    final int seq = _seq;
    final int generation = column.loadingSeq++;
    column.loading = true;
    column.error = '';
    setState(() {});
    try {
      final Map<String, dynamic> res = await _fetchColumn(
        column.id,
        cursor: column.cursor,
        shuffle: shuffle,
      );
      if (!mounted) return;
      if (seq != _seq) {
        // v3.14：新一轮刷新已经开始，但本栏还是当前请求就顺手把 loading 收掉。
        if (column.loadingSeq == generation + 1) column.loading = false;
        return;
      }
      // 本栏已有更新的请求在跑（[generation] 过时）：它的结果不该覆盖新请求。
      if (column.loadingSeq != generation + 1) return;
      if (res['ok'] != true) {
        column.loading = false;
        column.error = '${res['error'] ?? '加载失败'}';
        setState(() {});
        return;
      }
      final bool reset = res['reset'] == true;
      // v3.10 AC6：栏模式下也读 `hidden`，整页被过滤时给「被过滤」空态。
      final Object? hidden = res['hidden'];
      if (hidden is num && hidden.toInt() > 0) _filteredOut = true;
      final List<FeedItem> items = _itemsFromBooklist(res);
      column.cursor = '${res['cursor'] ?? ''}';
      column.hasMore = res['has_more'] != false;
      column.warming = res['warming'] == true;
      if (reset) {
        column.items.clear();
        column.leftIdx.clear();
        column.rightIdx.clear();
        column.leftHeight = 0;
        column.rightHeight = 0;
      }
      column.append(items);
      column.loading = false;
      _warmCovers(items);
      setState(() {});
      // 数据在后台补好了（豆瓣池冷启动等）：稍后自动重取一次本栏。
      if (column.warming && column.items.isEmpty) {
        // 记住这个定时器，页面销毁时取消掉（否则 widget test 会报 pending timer）。
        _warmingRetry = Timer(const Duration(seconds: 3), () {
          if (!mounted || seq != _seq) return;
          _loadColumn(column.id);
        });
      }
    } catch (e) {
      if (!mounted) return;
      if (column.loadingSeq == generation + 1) column.loading = false;
      if (_seq != seq || column.loadingSeq != generation + 1) {
        setState(() {});
        return;
      }
      column.error = '加载失败：$e';
      setState(() {});
    }
  }

  /// 首屏：按顺序给栏取第一页，`feed.column` 最多发 [_initialColumns] 个请求
  /// （`today` 那栏由 `feed.start` 直接带回，不额外发请求）。
  /// 后面的栏滚到底自动补，或直接点「加载更多」。
  Future<void> _loadInitialColumns() async {
    int requested = 0;
    for (final String id in _columnOrder) {
      if (requested >= _initialColumns) break;
      if (!_mountedGuard()) return;
      final _FeedColumn? column = _columns[id];
      if (column == null || column.items.isNotEmpty) continue;
      await _loadColumn(id);
      if (!_mountedGuard()) return;
      requested++;
    }
  }

  /// 页面还在且没有被新一轮刷新接管（下拉刷新 / 换一批会把 `_seq` 往前推）。
  bool _mountedGuard() {
    final _FeedColumn? first = _columnOrder.isEmpty
        ? null
        : _columns[_columnOrder.first];
    return mounted && !(first != null && first.loading && _loading);
  }

  /// 老后端退回路径：单栏瀑布流的「加载更多」。
  Future<void> _loadMore() async {
    if (_legacyLoadingMore || _loading || _exhausted) return;
    final int seq = ++_seq;
    _loadingMoreSeq = seq;
    setState(() => _legacyLoadingMore = true);
    try {
      final List<FeedItem> items = await _fetchMore();
      if (!mounted) return;
      // seq 令牌：下拉刷新 / 换一批把 `_seq` 往前推了，这一批就作废，
      // 避免旧批次的卡片盖掉新一轮的内容（串号）。
      if (seq != _seq || !_legacyLoadingMore) return;
      _applyLegacyItems(items);
      _warmCovers(items);
    } finally {
      // 出错 / 被新一轮接管时也要把「正在加载」放下，否则滚动预载就再也触发不了。
      if (mounted && _loadingMoreSeq == seq && _legacyLoadingMore) {
        setState(() => _legacyLoadingMore = false);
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

  /// 老后端退回路径：把一批卡片塞进单栏两列瀑布流。
  void _applyLegacyItems(List<FeedItem> items) {
    if (items.isEmpty) {
      if (!_exhausted) setState(() => _exhausted = true);
      return;
    }
    // 同一次浏览内按书名去重：兜底链每一轮 reshuffle 都是从同一候选池抽，
    // 不去重的话滑着滑着就会出现同一本书。
    final List<FeedItem> fresh = appendUniqueFeedItems(_legacyCards, items);
    if (fresh.isEmpty) {
      if (!_exhausted) setState(() => _exhausted = true);
      return;
    }
    final int start = _legacyCards.length;
    _legacyCards.addAll(fresh);
    items = fresh;
    for (int i = 0; i < items.length; i++) {
      // 贪心均衡：放进较短的一列。列高是增量维护的（见 [cardHeight]），
      // 不再每次 build 全量累加。
      final double h = cardHeight(items[i].aspect);
      final int idx = start + i;
      if (_legacyLeftHeight <= _legacyRightHeight) {
        _legacyLeftIdx.add(idx);
        _legacyLeftHeight += h;
      } else {
        _legacyRightIdx.add(idx);
        _legacyRightHeight += h;
      }
    }
    setState(() {});
  }

  /// 单张卡片的列高（封面 + 文字块 + 间距），与旧版全量累加口径一致。
  static double cardHeight(double aspect) => 1 / aspect + 96;

  /// 下拉手势 = 换一批（同一份逻辑，不区分来源）。
  ///
  /// 记下这一轮是手势发起的：下拉的圈由 `RefreshIndicator` 自己挂，
  /// 栏头按钮就不能再转一个（v3.10 AC1）。
  Future<void> _onPullRefresh() {
    _pullRefresh = true;
    return _refresh(shuffle: true);
  }

  /// v3.10 AC1：本轮刷新是不是由下拉手势发起的。
  ///
  /// 下拉自带 `RefreshIndicator` 的圈；只有非下拉的刷新（右上角「换一批」）
  /// 才允许栏头按钮自己转圈 —— 两者同帧就是用户看到的「两个转圈」。
  bool _pullRefresh = false;

  Future<void> _refresh({bool shuffle = false}) async {
    if (_refreshing || _loading) return;
    // 推 `_seq`：把手上还没回的网络请求作废，避免旧批次盖掉新一轮。
    _seq++;
    setState(() => _refreshing = true);
    try {
      await _resetAndStart(shuffle: shuffle);
    } finally {
      // 不管内部序号有没有被同步轮询改掉，转圈都必须收起来。
      if (mounted) {
        setState(() {
          _refreshing = false;
          _pullRefresh = false;
        });
      }
    }
  }

  /// 第一批：清掉旧会话，开新会话（下拉刷新 / 首次进入都走这里）。
  ///
  /// [shuffle] 为 true 时带 `shuffle:true`（换一批：后端打乱顺序与起点）。
  /// 返回整份 `feed.start` 响应，由 [_applyStart] 决定走栏目化还是单栏兜底。
  Future<Map<String, dynamic>> _fetchStart({bool shuffle = false}) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      setState(() => _error = '需要 Rust 引擎才能获取推荐');
      return const <String, dynamic>{};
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
        return res;
      }
      // feed 未实现（未知方法），继续兜底。
    } catch (e) {
      // v3.14：异常要给出错误提示，不能吞成「没有推荐」。
      if (mounted) setState(() => _error = '加载推荐失败：$e');
      _exhausted = true;
      return const <String, dynamic>{'ok': false, 'books': <FeedItem>[]};
    }
    _exhausted = true;
    return const <String, dynamic>{'ok': true, 'books': <FeedItem>[]};
  }

  /// 把 `feed.start` 的响应铺成界面状态。
  ///
  /// 返回里带 `columns`（非空列表）就走栏目化；老后端没有这个字段时，
  /// 退回单栏瀑布流（`feed.next` 继续往后补）。
  void _applyStart(Map<String, dynamic> res) {
    final Object? columns = res['columns'];
    final bool hasColumns =
        columns is List && columns.whereType<Map>().isNotEmpty;
    _columnMode = hasColumns;
    // v3.10 AC1：新栏目表到位才清旧栏目（见 [_dropColumns] 的注释）。
    _dropColumns();
    final List<FeedItem> firstPage = _itemsFromBooklist(res);
    _startItems = firstPage;
    if (!hasColumns) {
      // 老后端：单栏瀑布流，继续用 `feed.next` 往后补。
      _applyLegacyItems(firstPage);
      return;
    }
    for (final Object? raw in columns) {
      if (raw is! Map) continue;
      final Map<String, dynamic> json = Map<String, dynamic>.from(raw);
      final String id = '${json['id'] ?? ''}'.trim();
      if (id.isEmpty) continue;
      _columns[id] = _FeedColumn(
        id,
        '${json['title'] ?? ''}'.trim(),
        '${json['subtitle'] ?? ''}'.trim(),
      );
      _columnOrder.add(id);
    }
    // `feed.start` 已把当前栏的第一页带回（`books` + `column`），先铺进去；
    // 其余栏目由 [_loadInitialColumns] 各自取自己的第一页。
    final String current = '${res['column'] ?? ''}'.trim();
    if (_activeColumnId.isEmpty || !_columns.containsKey(_activeColumnId)) {
      _activeColumnId = current.isNotEmpty && _columns.containsKey(current)
          ? current
          : (_columnOrder.isEmpty ? '' : _columnOrder.first);
    }
    final _FeedColumn? first =
        current.isNotEmpty ? _columns[current] : null;
    if (first != null) {
      first.cursor = '${res['cursor'] ?? ''}';
      first.hasMore = res['has_more'] != false;
      first.warming = res['warming'] == true;
      first.append(firstPage);
    }
    setState(() {});
    _loadInitialColumns();
  }

  /// `feed.column`：取某栏一页（`cursor` 为空 = 该栏第一页 / 刷新本栏）。
  Future<Map<String, dynamic>> _fetchColumn(
    String columnId, {
    required String cursor,
    bool shuffle = false,
  }) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null || _sessionId.isEmpty) {
      return const <String, dynamic>{'ok': false, 'error': '需要 Rust 引擎才能获取推荐'};
    }
    final Map<String, dynamic> params = <String, dynamic>{
      'session_id': _sessionId,
      'column': columnId,
      'count': _pageSize,
      'cursor': cursor,
    };
    if (shuffle) params['shuffle'] = true;
    try {
      final Map<String, dynamic> res = await bridge.call('feed.column', params);
      if (res['ok'] == true) return res;
      return <String, dynamic>{'ok': false, 'error': '${res['error'] ?? '加载失败'}'};
    } catch (e) {
      return <String, dynamic>{'ok': false, 'error': '加载失败：$e'};
    }
  }

  /// 后续批次（老后端单栏路径）：往同一个会话要下一批；会话过期就新开会话。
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
    // 引擎可能整批都按 18+ / CBZ 过滤掉（`hidden` 计数）：据此给「被过滤」空态。
    final Object? hidden = res['hidden'];
    if (items.isEmpty && hidden is num && hidden.toInt() > 0) _filteredOut = true;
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
    try {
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
    } catch (e) {
      if (mounted) {
        setState(() {
          _loading = false;
          _error = '连接引擎失败：$e';
        });
      }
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
            onPressed: (_loading || _refreshing) ? null : _shuffleFromBar,
            // v3.8 AC1：请求中只置灰图标，不再多转一个圈（整屏只留一个加载提示）。
            icon: const Icon(Icons.autorenew_rounded),
          ),
        ],
      ),
      body: _buildBody(),
    );
  }

  Widget _buildBody() {
    // v3.8 AC1：刷新 / 同步 / 首次加载都只在 [_buildBodyInner] 里出一个转圈。
    //
    // 下拉手势的圈由 `RefreshIndicator` 自己挂在栏顶（`RefreshProgressIndicator`），
    // 整页中央的圈由 [_buildBodyInner] 画。两者不会同帧出现：中央圈那一支会
    // 把整页换成居中转圈（不再挂可滚动的卡片），而 `RefreshIndicator` 只有在
    // 真有下拉手势时才显示自己的圈 —— 探针 F 逐帧扫 40 帧验证。
    return RefreshIndicator(
      onRefresh: _onPullRefresh,
      color: kPrimary,
      displacement: 52,
      child: _buildBodyInner(),
    );
  }

  Widget _buildBodyInner() {
    if (_bridge == null) {
      return EmptyState(
          kind: EmptyStateKind.engineUnavailable, onRetry: _retryBridge);
    }
    // v3.8 AC1：同步 / 首次加载 / 刷新在没书时只显示「一个」转圈 + 当前步骤。
    // v3.10 AC1：整页没有卡片时，同步 / 首次加载 / 下拉刷新 / 换一批一律只画
    // 这一个居中圈；下拉的圈在 [_buildBody] 里被换成空占位，不会出现两个。
    if ((_syncing || _loading || _refreshing) && _hasNoCards && _error.isEmpty) {
      final String step = _syncStep.isNotEmpty
          ? _syncStep
          : (_syncing
              ? '正在同步 Z-Library 数据，请稍后…'
              : '正在加载推荐…');
      return Center(
        child: Column(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const CircularProgressIndicator(color: kPrimary),
            const SizedBox(height: 14),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 28),
              child: Text(step,
                  textAlign: TextAlign.center,
                  style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.5)),
            ),
          ],
        ),
      );
    }
    if (_hasNoCards) {
      // 搜索面板出现时，空态改成顶部一行文案，避免撑爆剩余高度。
      final Widget? quotaBar = _quotaFloatingBar();
      return Column(
        children: <Widget>[
          _searchBar(),
          Expanded(
            child: Stack(
              children: <Widget>[
                Positioned.fill(
                  child: _showSearchSheet ? _emptyHeadline() : _emptyState(),
                ),
                if (quotaBar != null)
                  Positioned(right: 0, top: 0, child: quotaBar),
              ],
            ),
          ),
          if (_showSearchSheet) _searchSheet(),
        ],
      );
    }
    final Widget? quotaBar = _quotaFloatingBar();
    return Column(
      children: <Widget>[
        _searchBar(),
        if (_columnMode && _columnOrder.isNotEmpty) _columnTabs(),
        Expanded(
          child: Stack(
            children: <Widget>[
              Positioned.fill(
                child: _columnMode ? _columnScroll() : _waterfallScroll(),
              ),
              if (quotaBar != null)
                Positioned(right: 0, top: 0, child: quotaBar),
            ],
          ),
        ),
        if (_showSearchSheet) _searchSheet(),
      ],
    );
  }

  /// 横向二级类目（v3.8）：各栏目做成标签横着排，点哪个就只显示哪一栏。
  Widget _columnTabs() {
    return SizedBox(
      height: 46,
      child: ListView(
        scrollDirection: Axis.horizontal,
        padding: const EdgeInsets.fromLTRB(10, 4, 10, 6),
        children: <Widget>[
          for (final String id in _columnOrder)
            Padding(
              padding: const EdgeInsets.only(right: 8),
              child: _columnTab(_columns[id]!),
            ),
        ],
      ),
    );
  }

  Widget _columnTab(_FeedColumn column) {
    final bool selected = column.id == _activeColumnId;
    return InkWell(
      key: ValueKey<String>('feed-column-tab-${column.id}'),
      borderRadius: BorderRadius.circular(18),
      onTap: () => _selectColumn(column.id),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 14),
        alignment: Alignment.center,
        decoration: BoxDecoration(
          color: selected ? kPrimary : Colors.transparent,
          borderRadius: BorderRadius.circular(18),
          border: Border.all(color: selected ? kPrimary : kLine),
        ),
        child: Text(
          column.title,
          style: TextStyle(
            fontSize: 13,
            fontWeight: selected ? FontWeight.w700 : FontWeight.w500,
            color: selected ? Colors.white : kInk,
            height: 1.2,
          ),
        ),
      ),
    );
  }

  /// 切换栏目：只换当前显示的那一栏，没加载过的栏目这时才去取第一页。
  void _selectColumn(String id) {
    if (id == _activeColumnId) return;
    setState(() => _activeColumnId = id);
    if (_scroll.hasClients) _scroll.jumpTo(0);
    _lastPrefetchPixels = -1;
    final _FeedColumn? column = _columns[id];
    if (column != null && column.items.isEmpty && !column.loading) {
      _loadColumn(id);
    }
  }

  /// 一本文也没有（栏目模式看各栏，老后端路径看单栏卡片）。
  bool get _hasNoCards {
    if (_columnMode) {
      for (final String id in _columnOrder) {
        final _FeedColumn column = _columns[id]!;
        if (column.items.isNotEmpty ||
            column.error.isNotEmpty ||
            column.warming) return false;
      }
      return true;
    }
    return _legacyCards.isEmpty;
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
  ///
  /// 框体高度由内容决定（不写死 44）：文字垂直居中、提示与输入同号，
  /// 右侧按钮固定 36×36，窄屏也不会溢出框外。
  Widget _searchBar() {
    final Widget searchBox = Container(
      padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Row(
        children: <Widget>[
          Icon(Icons.search_rounded, size: 18, color: kMuted),
          const SizedBox(width: 6),
          Expanded(
            child: TextField(
              key: const Key('feed-search-field'),
              controller: _searchController,
              textInputAction: TextInputAction.search,
              textAlignVertical: TextAlignVertical.center,
              style: TextStyle(fontSize: 14, color: kInk),
              decoration: InputDecoration(
                hintText: '搜索书名 / 作者',
                hintStyle: TextStyle(fontSize: 14, color: kMuted),
                isDense: false,
                // isCollapsed 关掉给「下划线 / 浮动标签」预留的那份内边距，
                // 否则文字会被顶上去、在框里偏上。
                isCollapsed: true,
                contentPadding:
                    const EdgeInsets.symmetric(vertical: 10, horizontal: 0),
                border: InputBorder.none,
              ),
              onSubmitted: (_) => _doSearch(),
            ),
          ),
          const SizedBox(width: 4),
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
              constraints: const BoxConstraints(
                  minWidth: 36, minHeight: 36, maxWidth: 36, maxHeight: 36),
              padding: EdgeInsets.zero,
              visualDensity: VisualDensity.compact,
              icon: Icon(Icons.arrow_forward_rounded, color: kPrimary),
            ),
        ],
      ),
    );
    // 搜索框占满整行；剩余额度改成悬浮在右侧的浮条（见 [_quotaFloatingBar]）。
    return Padding(
      padding: const EdgeInsets.fromLTRB(10, 4, 10, 8),
      child: searchBox,
    );
  }

  /// 剩余额度浮条：悬浮在内容区右侧，不占搜索框宽度；点一下重新读一次额度。
  Widget? _quotaFloatingBar() {
    if (_quota.isEmpty) return null;
    final Object? remaining = _quota['remaining'];
    if (remaining is! num) return null;
    final int left = remaining.toInt();
    final Color color = left == 0 ? kDanger : (left <= 2 ? kWarning : kInk);
    return Padding(
      padding: const EdgeInsets.only(top: 8),
      child: Material(
        color: Colors.transparent,
        child: InkWell(
          key: const Key('feed-quota-floating'),
          borderRadius: const BorderRadius.only(
            topLeft: Radius.circular(14),
            bottomLeft: Radius.circular(14),
          ),
          onTap: _loadQuota,
          child: Container(
            padding: const EdgeInsets.fromLTRB(10, 7, 12, 7),
            decoration: BoxDecoration(
              color: kCard.withOpacity(0.94),
              borderRadius: const BorderRadius.only(
                topLeft: Radius.circular(14),
                bottomLeft: Radius.circular(14),
              ),
              border: Border.all(color: kLine),
              boxShadow: <BoxShadow>[
                BoxShadow(
                  color: Colors.black.withOpacity(0.08),
                  blurRadius: 8,
                  offset: const Offset(-1, 2),
                ),
              ],
            ),
            child: Row(
              mainAxisSize: MainAxisSize.min,
              children: <Widget>[
                Icon(Icons.download_rounded, size: 14, color: color),
                const SizedBox(width: 4),
                Text(
                  '还剩 $left 本',
                  style: TextStyle(
                    fontSize: 11.5,
                    color: color,
                    fontWeight: FontWeight.w700,
                  ),
                ),
              ],
            ),
          ),
        ),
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
    // 每次进入搜索页（发搜索）先刷新一次额度（v3.14：不阻塞搜索本身）。
    unawaited(_loadQuota());
    if (!mounted) return;
    setState(() {
      _searching = true;
      _searchDone = false;
      _searchError = '';
    });
    final int seq = ++_searchSeq;
    try {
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
    } catch (e) {
      if (mounted && seq == _searchSeq) {
        setState(() {
          _searching = false;
          _searchError = '搜索失败：$e';
        });
      }
    }
  }

  /// 搜索结果里点「下载」：`download.run`（带封面/作者/格式，`auto_shelve: true`）→ 轮询。
  ///
  /// 成功时引擎内部已经写好书架（AC8），这里不再调 `bookshelf.add`。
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
        <String, dynamic>{
          'items': <Map<String, dynamic>>[
            <String, dynamic>{
              'title': title,
              'author': '${card['author'] ?? ''}'.trim(),
              'cover': '${card['cover'] ?? ''}'.trim(),
              'format': '${card['extension'] ?? ''}'.trim(),
            },
          ],
          'auto_shelve': true,
          'status': 'want',
        },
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
      if (!mounted || poll.state == 'cancelled') return;
      if (poll.state != 'done' || !poll.ok) {
        final String why = poll.state == 'timeout'
            ? '下载超时，可稍后在 Z-Library 页查看'
            : '${poll.error ?? '下载失败'}';
        _snack('下载失败：$why');
        return;
      }
      _snack('已下载并加入书架：$title');
      setState(() {
        _searchCards.removeWhere(
          (Map<String, dynamic> m) => '${m['title'] ?? ''}'.trim() == title,
        );
        _shelved.add(title);
      });
      // 下载完成后重新读一次额度，顶部额度条即时刷新（AC7）。
      await _loadQuota();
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
    // v3.8 AC7：整行可点，进书籍详情页（豆瓣简介 / 评分 / 短评 / 下载）。
    return InkWell(
      key: ValueKey<String>('feed-search-card-$index'),
      borderRadius: BorderRadius.circular(10),
      onTap: () => _openBook(feedItemFromJson(card)),
      child: Container(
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
          const SizedBox(width: 4),
          Icon(Icons.chevron_right_rounded, size: 18, color: kMuted),
          const SizedBox(width: 4),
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
      ),
    );
  }

  /// 栏目化滚动体：每个栏目一段（标题行 + 本栏瀑布流 + 本栏加载更多）。
  ///
  /// 空栏（没有卡片、也没在加载）直接不占位；栏与栏之间互不影响。
  Widget _columnScroll() {
    final _FeedColumn? column =
        _activeColumnId.isEmpty ? null : _columns[_activeColumnId];
    // v3.10 AC1：整页刷新时当前栏的卡片已被清掉，但栏头（带那一个转圈）仍要显示，
    // 否则整页没有任何指示器。
    final bool hasContent = column != null &&
        (column.items.isNotEmpty ||
            column.error.isNotEmpty ||
            column.warming ||
            column.loading ||
            (_refreshing && !_pullRefresh));
    return CustomScrollView(
      controller: _scroll,
      physics: const AlwaysScrollableScrollPhysics(),
      slivers: <Widget>[
        if (column != null && hasContent)
          SliverPadding(
            padding: const EdgeInsets.fromLTRB(10, 4, 10, 12),
            sliver: SliverToBoxAdapter(
              child: _columnSection(column),
            ),
          )
        else
          SliverFillRemaining(
            hasScrollBody: false,
            child: Center(
              child: Text(
                '这一栏暂时没有书，下拉可重新开始',
                style: TextStyle(fontSize: 12.5, color: kMuted),
              ),
            ),
          ),
        SliverPadding(
          padding: EdgeInsets.only(
              bottom: 96 + MediaQuery.viewPaddingOf(context).bottom),
        ),
      ],
    );
  }

  /// 一个栏目的整段：标题行（标题 + 副标题 + 只刷本栏的刷新图标）紧贴本栏瀑布流。
  Widget _columnSection(_FeedColumn column) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        _columnHeader(column),
        if (column.error.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(bottom: 8),
            child: Text(
              column.error,
              style: const TextStyle(fontSize: 12, color: kDanger, height: 1.4),
            ),
          ),
        _columnWaterfall(column),
        _columnFooter(column),
      ],
    );
  }

  Widget _columnHeader(_FeedColumn column) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 8),
      child: Row(
        children: <Widget>[
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(column.title,
                    style: TextStyle(
                        fontSize: 15,
                        fontWeight: FontWeight.w700,
                        color: kInk,
                        height: 1.3)),
                if (column.subtitle.isNotEmpty)
                  Padding(
                    padding: const EdgeInsets.only(top: 2),
                    child: Text(
                      column.subtitle,
                      style: TextStyle(
                          fontSize: 11.5, color: kMuted, height: 1.4),
                    ),
                  ),
              ],
            ),
          ),
          const SizedBox(width: 6),
          // v3.10 AC1：整页刷新（下拉 / 换一批）期间，当前栏的刷新图标就是那一个
          // 转圈（与下拉的 `RefreshProgressIndicator` 同一构件、同一颜色），
          // 别的栏一律不转 → 任一时刻整页只有一个圈。
          // 注意不能只靠 `onPressed: null` 置灰：Material 会连图标一起停渲。
          _columnRefreshButton(column),
        ],
      ),
    );
  }

  /// 栏头右侧的「只刷本栏」按钮。
  ///
  /// v3.10 AC1：整页刷新期间，当前栏的按钮图标就是那一个转圈（下拉时
  /// `RefreshIndicator` 自己的圈是另一个构件，两者不会同帧出现），
  /// 别的栏一律不转 —— 任一时刻整页只有一个圈。
  Widget _columnRefreshButton(_FeedColumn column) {
    final bool spinning = _columnSpinning(column);
    return IconButton(
      key: ValueKey<String>('feed-column-refresh-${column.id}'),
      tooltip: '刷新本栏',
      onPressed: spinning
          ? null
          : () => _loadColumn(column.id, shuffle: true),
      iconSize: 18,
      visualDensity: VisualDensity.compact,
      constraints: const BoxConstraints(minWidth: 32, minHeight: 32),
      icon: spinning
          ? const SizedBox(
              width: 16,
              height: 16,
              child: CircularProgressIndicator(strokeWidth: 2, color: kPrimary),
            )
          : Icon(Icons.refresh_rounded, color: kMuted),
    );
  }

  /// v3.10 AC1：某栏该不该转圈。
  ///
  /// 整页刷新时只有当前栏转（且必须转：那一轮当前栏的卡片被清掉，
  /// 别的栏还有卡时整页没有别的指示器）；单栏加载时只转本栏。
  bool _columnSpinning(_FeedColumn column) =>
      (_refreshing && !_pullRefresh && column.id == _activeColumnId) ||
      (column.loading && !_refreshing);

  /// 本栏的两列瀑布流（卡片按列高贪心分列，离屏不 build）。
  Widget _columnWaterfall(_FeedColumn column) {
    final double maxHeight = column.maxColumnHeight;
    return Row(
      key: column.key,
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Expanded(
          child: _columnSide(column, column.leftIdx, maxHeight),
        ),
        const SizedBox(width: 10),
        Expanded(
          child: _columnSide(column, column.rightIdx, maxHeight),
        ),
      ],
    );
  }

  Widget _columnSide(
      _FeedColumn column, List<int> idxs, double maxHeight) {
    if (idxs.isEmpty) {
      return SizedBox(height: maxHeight > 0 ? maxHeight : 1);
    }
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: <Widget>[
        for (int i = 0; i < idxs.length; i++) ...<Widget>[
          _columnCard(column, idxs[i], i),
          if (i < idxs.length - 1) const SizedBox(height: 12),
        ],
      ],
    );
  }

  Widget _columnCard(_FeedColumn column, int idx, int position) {
    final FeedItem item = column.items[idx];
    return RepaintBoundary(
      key: ValueKey<String>('feed-${column.id}-${item.title}-$position'),
      child: FeedCard(
        title: item.title,
        author: item.author,
        category: item.category,
        rating: item.rating,
        ratingSource: item.ratingSource,
        why: item.why,
        whySource: item.whySource,
        cover: item.cover,
        aspect: item.aspect,
        sourceLabel: item.sourceLabel,
        verdict: item.verdict,
        shelved: item.shelved || _shelved.contains(item.title),
        bridge: _bridge,
        onTap: () => _openBook(item),
        onDownloaded: _loadQuota,
      ),
    );
  }

  /// 本栏底部：显式「加载更多」/ 加载中 / 数据在后台准备中 / 已到本栏末尾。
  Widget _columnFooter(_FeedColumn column) {
    // 这一栏报错 / 空着时，底部不放「加载更多」（没有可续的数据）。
    if (column.error.isNotEmpty) return const SizedBox.shrink();
    // 整页刷新期间只留一个转圈（栏头图标，见 [_columnHeader]）。
    if (column.loading && !_refreshing) {
      return Padding(
        padding: const EdgeInsets.only(top: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            const SizedBox(
              width: 18,
              height: 18,
              child: CircularProgressIndicator(
                  strokeWidth: 2.2, color: kPrimary),
            ),
            const SizedBox(width: 8),
            Text('加载中…',
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
      );
    }
    if (column.warming) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 10),
        child: Center(
          child: Text('正在准备本栏数据，稍后自动重试…',
              style: TextStyle(fontSize: 12, color: kMuted)),
        ),
      );
    }
    if (!column.hasMore) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 10),
        child: Row(
          mainAxisAlignment: MainAxisAlignment.center,
          children: <Widget>[
            Container(width: 40, height: 1, color: kLine),
            const SizedBox(width: 10),
            Text('本栏到底了，下拉可重新开始',
                style: TextStyle(fontSize: 12, color: kMuted)),
            const SizedBox(width: 10),
            Container(width: 40, height: 1, color: kLine),
          ],
        ),
      );
    }
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 10),
      child: Center(
        child: TextButton(
          key: ValueKey<String>('feed-column-more-${column.id}'),
          onPressed: () => _loadColumn(column.id),
          style: TextButton.styleFrom(
            foregroundColor: kPrimary,
            minimumSize: const Size(0, 32),
            padding: const EdgeInsets.symmetric(horizontal: 12),
          ),
          child: const Text('加载更多'),
        ),
      ),
    );
  }

  /// 有卡片时的滚动体（老后端退回路径）：两列瀑布流 + 到底提示。
  ///
  /// 瀑布流是两列 `SliverList`（`SliverChildBuilderDelegate`），
  /// 离屏卡片不 build；`RepaintBoundary` key 保持与旧版一致。
  Widget _waterfallScroll() {
    final double maxColHeight = math.max(_legacyLeftHeight, _legacyRightHeight);
    return CustomScrollView(
      controller: _scroll,
      physics: const AlwaysScrollableScrollPhysics(),
      slivers: <Widget>[
        SliverPadding(
          padding: const EdgeInsets.fromLTRB(10, 6, 10, 10),
          sliver: SliverToBoxAdapter(
            child: Row(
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
          ),
        ),
        if (_legacyLoadingMore && !_refreshing)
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
    final List<int> idxs =
        which == 0 ? _legacyLeftIdx : _legacyRightIdx;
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
    final FeedItem item = _legacyCards[idx];
    return RepaintBoundary(
      key: ValueKey<String>('feed-${item.title}-$which-$position'),
      child: FeedCard(
        title: item.title,
        author: item.author,
        category: item.category,
        rating: item.rating,
        ratingSource: item.ratingSource,
        why: item.why,
        whySource: item.whySource,
        cover: item.cover,
        aspect: item.aspect,
        sourceLabel: item.sourceLabel,
        verdict: item.verdict,
        shelved: item.shelved || _shelved.contains(item.title),
        bridge: _bridge,
        onTap: () => _openBook(item),
        onDownloaded: _loadQuota,
      ),
    );
  }
}
