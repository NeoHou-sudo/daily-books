import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';

/// 我的评分（v3.10）：5 颗星 + 打 0 分 / 清除。
///
/// 「未评分」与「我打了零分」是两种状态，靠 `ratingSet` 区分：
/// `ratingSet == false` 是没评过；`ratingSet == true && userRating == 0` 是明确打了 0 星。
/// 点第 N 颗星 = 打 N 星；零分只能从「打 0 分」按钮进，清除回到未评分。
class BookRating extends StatefulWidget {
  const BookRating({
    super.key,
    required this.bookId,
    required this.ratingSet,
    required this.userRating,
    this.onChanged,
    this.bridge,
    this.starSize = 28,
  });

  /// 书架条目 id（`bookshelf.list` 里的 `id`）。
  final int bookId;

  /// 是否已经评过分。false = 未评分。
  final bool ratingSet;

  /// 当前评分（0.0–5.0，整数）。
  final double userRating;

  /// 写库成功后回调（父组件据此重新读取书架条目）。
  final VoidCallback? onChanged;

  /// 评分走的引擎。默认用全局实例；测试可传假桥。
  final NativeBridge? bridge;

  final double starSize;

  @override
  State<BookRating> createState() => _BookRatingState();
}

class _BookRatingState extends State<BookRating> {
  bool _ratingSet = false;
  double _rating = 0.0;
  bool _pending = false;

  /// 「未评分 → 已经打过分」时用来决定要不要显示「打 0 分」。
  int? get _stars => _ratingSet ? _rating.round() : null;

  @override
  void initState() {
    super.initState();
    _ratingSet = widget.ratingSet;
    _rating = widget.userRating;
  }

  @override
  void didUpdateWidget(BookRating oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.ratingSet != widget.ratingSet ||
        oldWidget.userRating != widget.userRating) {
      _ratingSet = widget.ratingSet;
      _rating = widget.userRating;
    }
  }

  Future<void> _rate(double value) async {
    final NativeBridge? bridge = widget.bridge ?? NativeBridge.instance;
    if (bridge == null) {
      _snack('评分需要本机引擎');
      return;
    }
    if (_pending) return;
    setState(() {
      _pending = true;
      _ratingSet = true;
      _rating = value;
    });
    try {
      final Map<String, dynamic> res = await bridge.call('books.rate', <String, dynamic>{
        'book_id': widget.bookId,
        'rating': value,
      });
      if (res['ok'] != true) {
        _rollback();
        _snack('${res['error'] ?? '评分失败'}');
        return;
      }
      widget.onChanged?.call();
    } catch (_) {
      _rollback();
      _snack('评分失败，请重试');
    } finally {
      setState(() => _pending = false);
    }
  }

  Future<void> _clear() async {
    final NativeBridge? bridge = widget.bridge ?? NativeBridge.instance;
    if (bridge == null) {
      _snack('评分需要本机引擎');
      return;
    }
    if (_pending) return;
    final bool wasSet = _ratingSet;
    final double was = _rating;
    setState(() {
      _pending = true;
      _ratingSet = false;
      _rating = 0.0;
    });
    try {
      final Map<String, dynamic> res = await bridge.call('books.rate', <String, dynamic>{
        'book_id': widget.bookId,
        'clear': true,
      });
      if (res['ok'] != true) {
        _ratingSet = wasSet;
        _rating = was;
        _snack('${res['error'] ?? '清除评分失败'}');
        return;
      }
      setState(() {
        _ratingSet = false;
        _rating = 0.0;
      });
      widget.onChanged?.call();
    } catch (_) {
      _ratingSet = wasSet;
      _rating = was;
      _snack('清除评分失败，请重试');
    } finally {
      setState(() => _pending = false);
    }
  }

  void _rollback() {
    setState(() {
      _ratingSet = widget.ratingSet;
      _rating = widget.userRating;
    });
  }

  void _snack(String text) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(text)));
  }

  @override
  Widget build(BuildContext context) {
    final double size = widget.starSize;
    final int? stars = _stars;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        // 星星 + 「打 0 分」「清除」：窄屏（对话框里 360dp 宽）放不下时按钮换行，
        // 不能溢出到对话框外面（溢出后按钮点不到，点上去只会关掉对话框）。
        Wrap(
          crossAxisAlignment: WrapCrossAlignment.center,
          spacing: 2,
          runSpacing: 2,
          children: <Widget>[
            Row(
              mainAxisSize: MainAxisSize.min,
              children: <Widget>[
                for (int i = 1; i <= 5; i++)
                  IconButton(
                    key: ValueKey<String>('rating-star-$i'),
                    icon: Icon(
                      stars != null && i <= stars
                          ? Icons.star_rounded
                          : Icons.star_border_rounded,
                      size: size,
                      color: stars != null && i <= stars ? kPrimary : kMuted,
                    ),
                    onPressed: _pending ? () {} : () => _rate(i.toDouble()),
                    tooltip: '$i 星',
                    padding: EdgeInsets.zero,
                    // Material 3 的 IconButton 默认会撑到 48×48（点击热区），5 颗星就是
                    // 240dp，超过手机对话框的内容宽度（约 232dp）。这里收紧成 32×32。
                    constraints:
                        const BoxConstraints.tightFor(width: 32, height: 32),
                    style: IconButton.styleFrom(
                      minimumSize: const Size(32, 32),
                      tapTargetSize: MaterialTapTargetSize.shrinkWrap,
                    ),
                  ),
              ],
            ),
            if (_ratingSet) _chipButton('打 0 分', () => _rate(0.0)),
            if (_ratingSet) _chipButton('清除', _clear),
          ],
        ),
        const SizedBox(height: 6),
        Text(
          bookRatingLabel(_ratingSet, _rating),
          style: TextStyle(fontSize: 12.5, color: _ratingSet ? kInk : kMuted),
        ),
      ],
    );
  }

  Widget _chipButton(String text, VoidCallback onPressed) => Padding(
        padding: const EdgeInsets.only(right: 6),
        child: TextButton(
          key: ValueKey<String>('rating-$text'),
          onPressed: _pending ? null : onPressed,
          style: TextButton.styleFrom(
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 2),
            minimumSize: Size.zero,
            tapTargetSize: MaterialTapTargetSize.shrinkWrap,
          ),
          child: Text(text, style: const TextStyle(fontSize: 12, color: kPrimary)),
        ),
      );
}

/// 评分文案：未评分 / 我给了 0 星 / 我给了 N 星（供单测直接调用）。
String bookRatingLabel(bool ratingSet, double userRating) {
  if (!ratingSet) return '未评分';
  final int stars = userRating.round();
  if (stars <= 0) return '我给了 0 星';
  return '我给了 $stars 星';
}

/// 把书架条目里的评分读出来（父组件预填用）。
RatingPreload ratingPreloadOf(Map<String, dynamic>? entry) {
  if (entry == null) return const RatingPreload();
  final Object? rawId = entry['id'];
  final int id = rawId is num ? rawId.toInt() : 0;
  final double rating = entry['user_rating'] is num
      ? (entry['user_rating'] as num).toDouble()
      : 0.0;
  return RatingPreload(
    bookId: id,
    ratingSet: entry['rating_set'] == true,
    userRating: rating,
  );
}

/// 书架条目里的评分预填值。
class RatingPreload {
  const RatingPreload({this.bookId = 0, this.ratingSet = false, this.userRating = 0.0});

  final int bookId;
  final bool ratingSet;
  final double userRating;
}