import 'dart:math' as math;

import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'cover_image.dart';
import 'feed_card.dart';

/// iBooks 仿真书架的一排：3 本封面 + 底部木质隔板（CustomPainter 渐变 + 纹理 + 阴影）。
///
/// 封面做轻微 3D 旋转与投影，底部叠进度条与「在读」圆角标。
class ShelfBoard extends StatelessWidget {
  const ShelfBoard({
    super.key,
    required this.items,
    required this.onTapBook,
    this.progressOf,
    this.onLongPressBook,
    this.overlayOf,
    this.bridge,
  });

  /// 这一排的书（调用方按 3 本切好）。
  final List<Map<String, dynamic>> items;

  final ValueChanged<Map<String, dynamic>> onTapBook;
  final void Function(Map<String, dynamic>)? onLongPressBook;

  /// 返回 0~100 的阅读进度。
  final double Function(Map<String, dynamic>)? progressOf;

  /// 每本书封面上要叠加的内容（进度条、在读标、选择框）。
  final Widget? Function(Map<String, dynamic>)? overlayOf;

  final NativeBridge? bridge;

  static const int _perRow = 3;
  static const double _coverAspect = 2 / 3;
  static const double _plankHeight = 22;

  @override
  Widget build(BuildContext context) {
    final List<Widget> row = <Widget>[];
    for (int i = 0; i < _perRow; i++) {
      if (i < items.length) {
        row.add(_cover(items[i], i));
      } else {
        // 空位也占 1/3 宽，避免只剩一两本时封面被拉大。
        row.add(const Expanded(child: SizedBox.shrink()));
      }
    }

    return Padding(
      padding: const EdgeInsets.only(bottom: 6),
      child: Column(
        children: <Widget>[
          Expanded(
            child: Row(
              crossAxisAlignment: CrossAxisAlignment.end,
              children: row,
            ),
          ),
          const SizedBox(height: 4),
          SizedBox(
            width: double.infinity,
            height: _plankHeight,
            child: CustomPaint(
              size: const Size(double.infinity, _plankHeight),
              painter: _WoodPlankPainter(),
            ),
          ),
        ],
      ),
    );
  }

  Widget _cover(Map<String, dynamic> entry, int index) {
    final String title = feedTextOf(entry['title'], fallback: '未命名');
    final String author = feedTextOf(entry['author']);
    final String cover = feedTextOf(entry['cover']);
    final double progress = (progressOf ?? _zeroProgress)(entry);
    final Widget? overlay = overlayOf?.call(entry);

    // 轻微 3D 旋转：中间一本立正，两侧略微外倾，配合投影形成「书立在架子上」。
    final double angle = index == 0 ? -0.045 : (index == 2 ? 0.045 : 0.0);
    return Expanded(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 5),
        child: Transform.rotate(
          angle: angle,
          alignment: Alignment.bottomCenter,
          child: GestureDetector(
            behavior: HitTestBehavior.opaque,
            onTap: () => onTapBook(entry),
            onLongPress: onLongPressBook == null
                ? null
                : () => onLongPressBook!(entry),
            child: Hero(
              tag: _heroTag(entry, title),
              child: AspectRatio(
                aspectRatio: _coverAspect,
                child: CoverImage(
                  src: cover,
                  title: title,
                  author: author,
                  category: feedTextOf(entry['category']),
                  radius: 4,
                  shadows: true,
                  bridge: bridge,
                  overlay: overlay ?? _statusOverlay(entry, progress),
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }

  static String _heroTag(Map<String, dynamic> entry, String title) {
    final Object? id = entry['id'];
    if (id != null && '$id'.isNotEmpty && '$id' != '0') return 'shelf-book-$id';
    return 'shelf-book-$title';
  }

  static double _zeroProgress(Map<String, dynamic> _) => 0;

  /// 默认叠层：底部进度条 + 在读圆角标。
  Widget _statusOverlay(Map<String, dynamic> entry, double progress) {
    final String status = feedTextOf(entry['status'], fallback: 'want');
    final bool reading = status == 'reading' && progress > 0 && progress < 100;
    return Positioned.fill(
      child: DecoratedBox(
        decoration: const BoxDecoration(
          gradient: LinearGradient(
            begin: Alignment.topCenter,
            end: Alignment.bottomCenter,
            stops: <double>[0.62, 1.0],
            colors: <Color>[Color(0x00000000), Color(0xB3000000)],
          ),
        ),
        child: Column(
          mainAxisAlignment: MainAxisAlignment.end,
          children: <Widget>[
            if (reading)
              Padding(
                padding: const EdgeInsets.fromLTRB(6, 0, 6, 3),
                child: Container(
                  padding:
                      const EdgeInsets.symmetric(horizontal: 6, vertical: 2),
                  decoration: BoxDecoration(
                    color: kPrimary,
                    borderRadius: BorderRadius.circular(8),
                  ),
                  child: const Text(
                    '在读',
                    style: TextStyle(fontSize: 9, color: Colors.white),
                  ),
                ),
              ),
            ClipRRect(
              borderRadius: const BorderRadius.only(
                bottomLeft: Radius.circular(4),
                bottomRight: Radius.circular(4),
              ),
              child: LinearProgressIndicator(
                value: (progress / 100).clamp(0.0, 1.0).toDouble(),
                minHeight: 3,
                backgroundColor: Colors.white24,
                color: kPrimary,
              ),
            ),
          ],
        ),
      ),
    );
  }
}

/// 木质隔板：竖向渐变 + 木纹细线 + 底部投影，颜色随主题明暗取深浅两套。
class _WoodPlankPainter extends CustomPainter {
  @override
  void paint(Canvas canvas, Size size) {
    final double w = size.width;
    final double h = size.height;

    // 板面：上亮下暗的木色渐变。
    final Paint face = Paint()
      ..shader = const LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: <Color>[
          Color(0xFFF0E4CB),
          Color(0xFFD9C6A3),
          Color(0xFFC3AB84),
        ],
        stops: <double>[0.0, 0.55, 1.0],
      ).createShader(Offset.zero & size);
    canvas.drawRect(Offset.zero & size, face);

    // 木纹：伪随机细线（确定性，不随重建变化）。
    final Paint grain = Paint()
      ..strokeWidth = 0.7
      ..style = PaintingStyle.stroke;
    final math.Random random = math.Random(20261225);
    for (int i = 0; i < 46; i++) {
      final double y = random.nextDouble() * h;
      final double x0 = random.nextDouble() * w * 0.2;
      final double x1 = x0 + w * (0.35 + random.nextDouble() * 0.6);
      grain.color = Color.fromARGB(
        14 + (random.nextInt(18)),
        92,
        70,
        44,
      );
      canvas.drawLine(Offset(x0, y),
          Offset(x1, y + (random.nextDouble() - 0.5) * 2.4), grain);
    }

    // 顶部高光线（受光面）。
    canvas.drawLine(
      const Offset(0, 0.6),
      Offset(w, 0.6),
      Paint()
        ..strokeWidth = 1.2
        ..color = const Color(0x66FFFDF4),
    );

    // 底部投影（落在下一排书上方）。
    final Paint shadow = Paint()
      ..shader = const LinearGradient(
        begin: Alignment.topCenter,
        end: Alignment.bottomCenter,
        colors: <Color>[Color(0x33000000), Color(0x00000000)],
      ).createShader(Rect.fromLTRB(0, h, w, h + 8));
    canvas.drawRect(Rect.fromLTRB(0, h, w, h + 8), shadow);

    // 左右两端的深色收边。
    final Paint edge = Paint()..color = const Color(0x3D4A3220);
    canvas.drawLine(Offset.zero, Offset(0, h), edge);
    canvas.drawLine(Offset(w, 0), Offset(w, h), edge);
  }

  @override
  bool shouldRepaint(_WoodPlankPainter old) => false;
}
