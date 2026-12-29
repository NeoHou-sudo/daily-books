import 'dart:async';

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'cover_image.dart';
import 'download_wait.dart';

/// 推荐页瀑布流卡片。
///
/// 封面按 [aspect] 错落（2:3 / 3:4 / 4:5），底部三个操作就地改状态，
/// 卡片高度不重新计算，滚动位置不动。
class FeedCard extends StatefulWidget {
  const FeedCard({
    super.key,
    required this.title,
    this.author = '',
    this.category = '',
    this.rating,
    this.ratingSource = RatingSource.none,
    this.why = '',
    this.whySource = 'template',
    this.cover = '',
    required this.aspect,
    this.sourceLabel = '',
    this.verdict = '',
    this.shelved = false,
    this.bridge,
    this.onTap,
    this.onDownloaded,
  });

  final String title;
  final String author;
  final String category;
  final double? rating;

  /// 评分来源（决定徽标上的「豆瓣」/「zlib」小字）。
  final RatingSource ratingSource;

  final String why;

  /// 推荐理由来源（`llm` 时卡片显示「AI 补充」小标记）。
  final String whySource;

  final String cover;

  /// 宽 / 高（瀑布流错落比例）。
  final double aspect;

  /// 来源标识（「Z-Library 推荐」「书库」等）；为空不显示。
  final String sourceLabel;

  final String verdict;
  final bool shelved;
  final NativeBridge? bridge;

  /// 点封面（进阅读器）；操作按钮各自的点击不被吞掉。
  final VoidCallback? onTap;

  /// 后台下载完成（成功）后回调：推荐页据此刷新顶部额度条。
  final VoidCallback? onDownloaded;

  @override
  State<FeedCard> createState() => _FeedCardState();
}

class _FeedCardState extends State<FeedCard> {
  String _verdict = '';
  bool _shelved = false;
  bool _busyLike = false;
  bool _busyShelf = false;

  @override
  void initState() {
    super.initState();
    _verdict = widget.verdict;
    _shelved = widget.shelved;
  }

  @override
  void didUpdateWidget(FeedCard oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.title != widget.title) {
      _verdict = widget.verdict;
      _shelved = widget.shelved;
    }
  }

  // ------------------------------------------------------------ 操作

  Future<void> _onLike() => _setVerdict(_verdict == 'like' ? '' : 'like');

  Future<void> _onDislike() =>
      _setVerdict(_verdict == 'dislike' ? '' : 'dislike');

  Future<void> _setVerdict(String next) async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available || _busyLike) return;
    setState(() => _busyLike = true);

    if (next.isEmpty) {
      // 取消反馈：`feedback.remove` 需要 title_key，先 set 一次拿到 key 再删。
      final String flipped = _verdict == 'like' ? 'dislike' : 'like';
      final Map<String, dynamic> probe = await bridge.call(
        'feedback.set',
        <String, dynamic>{'title': widget.title, 'verdict': flipped},
      );
      final Object? key = probe['ok'] == true ? probe['title_key'] : null;
      if (!mounted) return;
      if (key is String && key.isNotEmpty) {
        final Map<String, dynamic> res = await bridge.call(
          'feedback.remove',
          <String, dynamic>{'title_key': key},
        );
        if (!mounted) return;
        setState(() {
          _busyLike = false;
          if (res['ok'] == true) {
            _verdict = '';
            _showSnack('已取消反馈');
          } else {
            _showSnack('取消反馈失败：${res['error'] ?? '未知错误'}');
          }
        });
      }
      return;
    }

    final Map<String, dynamic> res = await bridge.call(
      'feedback.set',
      <String, dynamic>{'title': widget.title, 'verdict': next},
    );
    if (!mounted) return;
    setState(() {
      _busyLike = false;
      if (res['ok'] == true) {
        _verdict = next;
        _showSnack(next == 'like' ? '已记录：喜欢' : '已记录：不感兴趣');
      } else {
        _showSnack('操作失败：${res['error'] ?? '未知错误'}');
      }
    });
  }

  Future<void> _onShelf() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available || _busyShelf || _shelved) return;
    setState(() => _busyShelf = true);
    // `download: true`：入架后引擎内部直接排队下载（AC6）。
    final Map<String, dynamic> res = await bridge.call(
      'bookshelf.add',
      <String, dynamic>{
        'title': widget.title,
        'author': widget.author,
        'cover': widget.cover,
        'category': widget.category,
        'status': 'want',
        'download': true,
      },
    );
    if (!mounted) return;
    if (res['ok'] != true) {
      setState(() {
        _busyShelf = false;
        _showSnack('加入书架失败：${res['error'] ?? '未知错误'}');
      });
      return;
    }
    final String jobId = '${res['job_id'] ?? ''}';
    setState(() {
      _busyShelf = false;
      _shelved = true;
    });
    if (jobId.isEmpty) {
      // v3.11 AC2：额度用尽 / 未配置下载时，引擎会回传具体原因（`download_error`）。
      final String downloadError = '${res['download_error'] ?? ''}'.trim();
      if (downloadError.isNotEmpty) {
        _showSnack('已加入书架，但没开始下载：$downloadError');
      } else {
        // 额度用尽 / 未配置下载：书已进书架，但没排队下载。
        _showSnack('已加入书架：${widget.title}');
      }
      return;
    }
    _showSnack('已加入书架，正在后台下载…');
    unawaited(_waitShelfDownload(bridge, jobId));
  }

  /// 后台等这次下载结束，结束时提示成功 / 失败（不阻塞界面）。
  Future<void> _waitShelfDownload(NativeBridge bridge, String jobId) async {
    final DownloadPoll poll = await waitDownload(
      bridge,
      jobId: jobId,
      title: widget.title,
      isCancelled: () => !mounted,
    );
    if (!mounted || poll.state == 'cancelled') return;
    if (poll.state == 'done' && poll.ok) {
      _showSnack('已下载并加入书架：《${widget.title}》');
      widget.onDownloaded?.call();
    } else if (poll.state == 'timeout') {
      _showSnack('《${widget.title}》还在后台下载，可稍后在 Z-Library 页查看');
    } else {
      _showSnack('《${widget.title}》下载失败：${poll.error ?? '下载失败'}');
    }
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context)
        .showSnackBar(SnackBar(content: Text(message)));
  }

  // ------------------------------------------------------------ 界面

  /// 瀑布流里的卡片宽度（两列均分，减 padding 与列间距）。
  static const double _cardWidth = 170;

  @override
  Widget build(BuildContext context) {
    // RepaintBoundary：滚动时卡片各自独立绘制，减少整屏重绘。
    final Widget card = RepaintBoundary(child: _cardBody(context));
    if (widget.onTap == null) return card;
    return Stack(
      children: <Widget>[
        card,
        // 透明点击层只盖封面，按钮区在其下方。
        PositionedDirectional(
          top: 0,
          start: 0,
          child: InkWell(
            borderRadius: const BorderRadius.vertical(top: Radius.circular(14)),
            onTap: widget.onTap,
            child:
                SizedBox(width: _cardWidth, height: _cardWidth / widget.aspect),
          ),
        ),
      ],
    );
  }

  Widget _cardBody(BuildContext context) {
    final TextTheme textTheme = Theme.of(context).textTheme;
    return Container(
      margin: const EdgeInsets.only(bottom: 12),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: kLine),
      ),
      child: ClipRRect(
        borderRadius: BorderRadius.circular(14),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: <Widget>[
            AspectRatio(
              aspectRatio: widget.aspect,
              child: Hero(
                tag: 'feed-cover-${widget.title}',
                child: CoverImage(
                  src: widget.cover,
                  title: widget.title,
                  author: widget.author,
                  category: widget.category,
                  radius: 10,
                  shadows: false,
                  bridge: widget.bridge,
                  overlay: _ratingBadge(),
                ),
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(12, 10, 12, 4),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Text(
                    widget.title,
                    maxLines: 2,
                    overflow: TextOverflow.ellipsis,
                    style: textTheme.titleSmall?.copyWith(
                      fontWeight: FontWeight.w600,
                      color: kInk,
                      height: 1.3,
                    ),
                  ),
                  if (widget.author.isNotEmpty) ...<Widget>[
                    const SizedBox(height: 3),
                    Text(
                      widget.author,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.bodySmall?.copyWith(color: kMuted),
                    ),
                  ],
                  if (widget.sourceLabel.isNotEmpty) ...<Widget>[
                    const SizedBox(height: 2),
                    Text(
                      widget.sourceLabel,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 11, color: kMuted),
                    ),
                  ],
                  if (widget.why.isNotEmpty) ...<Widget>[
                    const SizedBox(height: 6),
                    // 推荐理由是后台用大模型写的时，挂一个小标记（与桌面端口径一致）。
                    if (widget.whySource == 'llm') ...<Widget>[
                      _llmMark(),
                      const SizedBox(height: 3),
                    ],
                    Text(
                      widget.why,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                      style: textTheme.bodySmall?.copyWith(
                        color: kMuted,
                        height: 1.45,
                      ),
                    ),
                  ],
                ],
              ),
            ),
            Padding(
              padding: const EdgeInsets.fromLTRB(12, 2, 12, 10),
              child: Row(
                children: <Widget>[
                  _action(
                    label: '喜欢',
                    icon: Icons.favorite_rounded,
                    active: _verdict == 'like',
                    enabled: !_busyLike,
                    onTap: _onLike,
                  ),
                  _action(
                    label: '不感兴趣',
                    icon: Icons.block_rounded,
                    active: _verdict == 'dislike',
                    enabled: !_busyLike,
                    onTap: _onDislike,
                  ),
                  const Spacer(),
                  _action(
                    label: _shelved ? '已加入书架' : '加入书架',
                    icon: _shelved
                        ? Icons.check_rounded
                        : Icons.add_shopping_cart_outlined,
                    active: _shelved,
                    enabled: !_busyShelf && !_shelved,
                    onTap: _shelved ? null : _onShelf,
                  ),
                ],
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _action({
    required String label,
    required IconData icon,
    required bool active,
    required bool enabled,
    required VoidCallback? onTap,
  }) {
    return Tooltip(
      message: label,
      child: IconButton(
        onPressed: enabled ? onTap : null,
        tooltip: label,
        visualDensity: VisualDensity.compact,
        iconSize: 20,
        color: active ? kPrimary : kMuted,
        icon: Icon(active ? Icons.check_circle_rounded : icon),
      ),
    );
  }

  /// 「AI 补充」小标记：推荐理由由大模型后台补写时显示。
  Widget _llmMark() {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 5, vertical: 2),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(6),
        border: Border.all(color: kLine),
      ),
      child: Text(
        'AI 补充',
        style: TextStyle(fontSize: 9, color: kPrimary, fontWeight: FontWeight.w600),
      ),
    );
  }

  Widget _ratingBadge() {
    final double? rating = widget.rating;
    if (rating == null || rating <= 0) return const SizedBox.shrink();
    final String source = ratingSourceLabel(widget.ratingSource);
    return Positioned(
      right: 6,
      top: 6,
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 7, vertical: 3),
        decoration: BoxDecoration(
          color: const Color(0xCC000000),
          borderRadius: BorderRadius.circular(10),
        ),
        child: Row(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            const Icon(
              Icons.star_rounded,
              size: 11,
              color: Color(0xFFFFD54F),
            ),
            const SizedBox(width: 2),
            Text(
              rating.toStringAsFixed(1),
              style: const TextStyle(fontSize: 10, color: Colors.white),
            ),
            if (source.isNotEmpty) ...<Widget>[
              const SizedBox(width: 2),
              Text(
                source,
                style: const TextStyle(
                    fontSize: 8, color: Color(0xCCFFFFFF)),
              ),
            ],
          ],
        ),
      ),
    );
  }
}

// ---------------------------------------------------------------------------
//  卡片数据与公共取值助手（Feed / 书架共用）
// ---------------------------------------------------------------------------

String feedTextOf(Object? raw, {String fallback = ''}) {
  final String text = raw == null ? '' : '$raw'.trim();
  return text.isEmpty ? fallback : text;
}

int feedIntOf(Object? raw) {
  if (raw is num) return raw.toInt();
  if (raw is String) return int.tryParse(raw) ?? 0;
  return 0;
}

/// 评分来源：决定卡片徽标与详情页上标哪个出处。
enum RatingSource {
  /// 没有评分（不显示徽标）。
  none,

  /// 豆瓣 10 分制（引擎 `douban_rating` 或 `douban.rating`）。
  douban,

  /// Z-Library 5 分制（引擎 `rating` / `composite`），按原样显示（5.0 就写 5.0）。
  zlib,
}

String ratingSourceLabel(RatingSource source) {
  switch (source) {
    case RatingSource.douban:
      return '豆瓣';
    case RatingSource.zlib:
      return 'zlib';
    case RatingSource.none:
      return '';
  }
}

/// 卡片实际显示的评分与它的来源。
///
/// 规则：优先豆瓣 10 分制；没有豆瓣分才用 Z-Library 的 5 分制，且按原样显示。
class RatingDisplay {
  const RatingDisplay({this.value, this.source = RatingSource.none});

  /// 评分（豆瓣 10 分制 / Z-Library 5 分制，各按自己的分制）；无评分时为 null。
  final double? value;
  final RatingSource source;

  bool get isEmpty => value == null || (value ?? 0) <= 0;

  /// 徽标 / chip 上的文本，如 `8.9`（无评分时为空串）。
  String get label => isEmpty ? '' : '${value!.toStringAsFixed(1)}';
}

/// 从一条书单 JSON 里解出评分显示。
///
/// 字段口径：
/// - `douban_rating`（v3.4 新字段）或 `douban.rating`（嵌套）：10 分制，原样显示；
/// - `rating` / `composite`：`rating_scale >= 10` 的按 10 分制（豆瓣来源）原样显示，
///   其余按 Z-Library 的 5 分制原样显示。
///   v3.10 起不再把 Z-Library 的 5 分制 ×2：5.0 分显示成「10.0 zlib」是用户点名的毛刺，
///   也和详情页的「zlib 5.0」对不上。
/// `preferDouban` 为 false 时跳过豆瓣字段（用于「只有 zlib 分」的兜底判定）。
RatingDisplay ratingDisplayOf(
  Map<String, dynamic> json, {
  bool preferDouban = true,
}) {
  if (preferDouban) {
    final double? douban = _numOf(json['douban_rating']) ??
        _doubanRatingIn(json['douban']);
    if (douban != null && douban > 0) {
      return RatingDisplay(value: douban, source: RatingSource.douban);
    }
  }
  final double? score = _numOf(json['rating']) ?? _numOf(json['composite']);
  if (score != null && score > 0) {
    final double? scale = _numOf(json['rating_scale']);
    final bool isTenScale = scale != null && scale >= 10.0;
    final double cap = isTenScale ? 10.0 : 5.0;
    return RatingDisplay(
      value: score.clamp(0.0, cap).toDouble(),
      source: isTenScale ? RatingSource.douban : RatingSource.zlib,
    );
  }
  return const RatingDisplay();
}

double? _numOf(Object? raw) => raw is num ? raw.toDouble() : null;

double? _doubanRatingIn(Object? raw) {
  if (raw is! Map) return null;
  final Object? nested = Map<String, dynamic>.from(raw)['rating'];
  return nested is num ? nested.toDouble() : null;
}

/// 瀑布流的一张卡数据。
class FeedItem {
  const FeedItem({
    required this.title,
    this.author = '',
    this.category = '',
    this.rating,
    this.ratingSource = RatingSource.none,
    this.why = '',
    this.whySource = 'template',
    this.cover = '',
    this.aspect = 2 / 3,
    this.sourceLabel = '',
    this.verdict = '',
    this.shelved = false,
    this.raw = const <String, dynamic>{},
  });

  final String title;
  final String author;
  final String category;
  final double? rating;
  final RatingSource ratingSource;
  final String why;

  /// 推荐理由来源（`template` 模板文案 / `llm` 大模型补写）。
  final String whySource;

  final String cover;
  final double aspect;

  /// 来源标识（`Z-Library 推荐` / `书库` 等），为空不显示。
  final String sourceLabel;

  final String verdict;
  final bool shelved;

  /// 书单接口返回的原始 JSON（详情页用：url / abstract / note / tags 等）。
  final Map<String, dynamic> raw;
}

/// 从一条书单 JSON 构造 [FeedItem]。
///
/// `card_aspect` 由标题 hash 决定（与桌面端 `hash(core_key) % 3` 一致）：
/// 2:3 / 3:4 / 4:5。
FeedItem feedItemFromJson(Map<String, dynamic> json, {NativeBridge? bridge}) {
  final String title = feedTextOf(json['title'], fallback: '未命名');
  final RatingDisplay rating = ratingDisplayOf(json);
  int hash = 11;
  for (final int code in title.codeUnits) {
    hash = (hash * 31 + code) & 0x7fffffff;
  }
  const List<double> ratios = <double>[2 / 3, 3 / 4, 4 / 5];
  final String author = feedTextOf(json['author']);
  final String meta = feedTextOf(json['meta']);
  return FeedItem(
    title: title,
    author: author,
    category: feedTextOf(json['category']),
    rating: rating.value,
    ratingSource: rating.source,
    // 「为什么推荐」为空时退回简介行；简介行和作者一样就不再重复显示一遍。
    why: feedTextOf(json['why'], fallback: meta == author ? '' : meta),
    whySource: feedTextOf(json['why_source']),
    cover: feedTextOf(json['cover']),
    aspect: ratios[hash % ratios.length],
    sourceLabel: feedTextOf(json['source_label']),
    raw: json,
  );
}

/// 封面为空时向引擎要一张设计封面 data URI；失败返回空串，
/// 由 [CoverImage] 本地自绘兜底（绝不空白）。
Future<String> feedEnsureCover(
  FeedItem item, {
  required NativeBridge? bridge,
}) async {
  if (item.cover.trim().isNotEmpty) return item.cover;
  if (bridge == null || !bridge.available) return '';
  final Map<String, dynamic> res = await bridge.call(
    'covers.design',
    <String, dynamic>{
      'title': item.title,
      'author': item.author,
      'category': item.category,
    },
  );
  if (res['ok'] == true && res['data_uri'] is String) {
    return '${res['data_uri']}';
  }
  return '';
}
