// 折页仿真翻页的几何与跟手策略，移植自开源阅读（Legado）。
//
// 来源：https://github.com/HapeLee/legado-with-MD3
//   feature/reader/core/transition/PageCurlGeometry.kt
//   feature/reader/core/transition/ReaderCanvasSurface.kt（折页绘制与阴影）
// 许可：GNU General Public License v3.0（见仓库根目录 LICENSES/GPL-3.0.txt 与 NOTICE）。
// 移植时只做了 Dart 语法转换与 Compose Canvas → dart:ui Canvas 的绘制接口替换，算法逐行对应。

library;

import 'dart:math' as math;
import 'dart:typed_data' show Float64List;
import 'dart:ui' as ui;

import 'package:flutter/material.dart';

/// 翻页方向：往后翻 / 往前翻（对应 Legado 的 `ReaderTurnDirection`）。
enum CurlDirection { previous, next }

/// 折页三个阴影的峰值颜色（与 Legado `ReaderCurlVisualPolicy` 一致）。
class CurlVisualPolicy {
  static const int backShadowDarkArgb = 0x99111111;
  static const int frontShadowDarkArgb = 0x4D111111;
  static const int folderShadowDarkArgb = 0x73333333;
}

/// 折页上的一个点。
class CurlPoint {
  const CurlPoint(this.x, this.y);

  final double x;
  final double y;

  bool get isFinite => x.isFinite && y.isFinite;

  @override
  bool operator ==(Object other) =>
      other is CurlPoint && other.x == x && other.y == y;

  @override
  int get hashCode => Object.hash(x, y);

  @override
  String toString() => 'CurlPoint($x, $y)';
}

/// 折页背面（镜像）的仿射矩阵参数。
class CurlMirror {
  const CurlMirror({
    required this.scaleX,
    required this.skewX,
    required this.skewY,
    required this.scaleY,
    required this.translateX,
    required this.translateY,
  });

  final double scaleX;
  final double skewX;
  final double skewY;
  final double scaleY;
  final double translateX;
  final double translateY;
}

/// 一帧折页的完整几何。
class PageCurlFrame {
  const PageCurlFrame({
    required this.touch,
    required this.corner,
    required this.control1,
    required this.control2,
    required this.start1,
    required this.start2,
    required this.end1,
    required this.end2,
    required this.vertex1,
    required this.vertex2,
    required this.degrees,
    required this.touchToCornerDistance,
    required this.mirror,
  });

  final CurlPoint touch;
  final CurlPoint corner;
  final CurlPoint control1;
  final CurlPoint control2;
  final CurlPoint start1;
  final CurlPoint start2;
  final CurlPoint end1;
  final CurlPoint end2;
  final CurlPoint vertex1;
  final CurlPoint vertex2;
  final double degrees;
  final double touchToCornerDistance;
  final CurlMirror mirror;

  bool get isValid => <CurlPoint>[
        touch,
        corner,
        control1,
        control2,
        start1,
        start2,
        end1,
        end2,
        vertex1,
        vertex2,
      ].every((CurlPoint p) => p.isFinite);
}

/// 折页的跟手 / 收尾策略（与 Legado `ReaderCurlTouchPolicy` 一致）。
class CurlTouchPolicy {
  /// 收尾下限占基准的比例。
  static const double minSettleFraction = 0.25;

  /// 默认基准时长（毫秒），对应阅读设置里的「适中」挡。
  static const int baseDurationMillis = 360;

  /// 收尾时长：按剩余折页距离折算到 [base]。
  static int settleDurationMillis(
    double currentX,
    double targetX,
    double pageWidth, {
    int base = baseDurationMillis,
  }) {
    if (pageWidth <= 0 || base <= 0) return 0;
    final double distance = (targetX - currentX).abs();
    if (distance < 0.01) return 0;
    final int minDuration = (base * minSettleFraction).toInt();
    final int value = (base * distance / pageWidth).toInt();
    return math.max(value, math.max(minDuration, 1));
  }

  /// 手指拖动时的触点 X：离开角落一小段，避免折页塌成一条线。
  static double dragX(
    CurlDirection direction,
    double rawX,
    double pageWidth, {
    double snapFraction = 0.04,
  }) {
    if (pageWidth <= 0) return rawX;
    final double inset = math.max(pageWidth * snapFraction, 1.0);
    if (direction == CurlDirection.previous) {
      return rawX.clamp(inset, pageWidth).toDouble();
    }
    return rawX.clamp(0.0, pageWidth - inset).toDouble();
  }

  /// 收尾时把折页从角落插值出来（新页不会突然弹出）。
  static double revealX(
    CurlDirection direction,
    double targetX,
    double pageWidth,
    double revealProgress,
  ) {
    if (pageWidth <= 0) return targetX;
    final double cornerX =
        direction == CurlDirection.next ? pageWidth : 0.0;
    final double progress = revealProgress.clamp(0.0, 1.0).toDouble();
    return cornerX + (targetX - cornerX) * progress;
  }

  static double programmaticX(CurlDirection direction, double pageWidth) {
    return direction == CurlDirection.previous ? 0.0 : pageWidth * 0.9;
  }

  static double settledX(CurlDirection direction, bool committed, double pageWidth) {
    if (direction == CurlDirection.previous) {
      return committed ? pageWidth : -pageWidth;
    }
    return committed ? -pageWidth : pageWidth;
  }

  static double cornerY(CurlDirection direction, double capturedY, double pageHeight) {
    if (direction == CurlDirection.previous) return pageHeight;
    return capturedY <= pageHeight / 2 ? 0.0 : pageHeight;
  }

  static double settledY(double cornerY, double pageHeight) {
    return cornerY <= pageHeight / 2 ? 1.0 : pageHeight;
  }

  static double dragY(
    CurlDirection direction,
    double capturedY,
    double currentY,
    double pageHeight,
  ) {
    if (pageHeight <= 0) return currentY;
    if (direction == CurlDirection.previous) return pageHeight;
    if (capturedY > pageHeight / 3 && capturedY < pageHeight / 2) return 1.0;
    if (capturedY >= pageHeight / 2 && capturedY < pageHeight * 2 / 3) {
      return pageHeight;
    }
    return currentY;
  }

  static double programmaticY(CurlDirection direction, double sourceY, double pageHeight) {
    if (direction == CurlDirection.previous) return pageHeight;
    return sourceY > pageHeight / 2 ? pageHeight * 0.9 : 1.0;
  }
}

/// 折页几何计算（移植自 Legado `PageCurlGeometry`）。
class PageCurlGeometry {
  static PageCurlFrame? calculate(
    double width,
    double height,
    double inputX,
    double inputY, {
    CurlPoint? lockedCorner,
  }) {
    if (width <= 0 || height <= 0) return null;
    final CurlPoint corner = lockedCorner ??
        CurlPoint(
          inputX <= width / 2 ? 0.0 : width,
          inputY <= height / 2 ? 0.0 : height,
        );
    // 收尾动画把触点送出页外让折页连同阴影滑出屏幕；页外触点保持原值，
    // 页内收敛到 0.1 边界避免 0 值退化。
    CurlPoint touch = CurlPoint(
      inputX < 0 || inputX > width ? inputX : inputX.clamp(0.1, width - 0.1).toDouble(),
      inputY.clamp(0.1, height - 0.1).toDouble(),
    );

    (CurlPoint, CurlPoint) controls(CurlPoint point) {
      final double middleX = (point.x + corner.x) / 2;
      final double middleY = (point.y + corner.y) / 2;
      final double dxRaw = corner.x - middleX;
      final double dx = dxRaw.abs() < 0.0001 ? 0.0001 : dxRaw;
      final double dyRaw = corner.y - middleY;
      final double dy = dyRaw.abs() < 0.0001 ? 0.1 : dyRaw;
      return (
        CurlPoint(
          middleX - (corner.y - middleY) * (corner.y - middleY) / dx,
          corner.y,
        ),
        CurlPoint(
          corner.x,
          middleY - (corner.x - middleX) * (corner.x - middleX) / dy,
        ),
      );
    }

    (CurlPoint, CurlPoint) c = controls(touch);
    CurlPoint control1 = c.$1;
    CurlPoint control2 = c.$2;
    CurlPoint start1 = CurlPoint(control1.x - (corner.x - control1.x) / 2, corner.y);
    if (touch.x > 0 && touch.x < width && (start1.x < 0 || start1.x > width)) {
      if (start1.x < 0) start1 = CurlPoint(width - start1.x, start1.y);
      final double f1 = math.max((corner.x - touch.x).abs(), 0.1);
      final double f2 = width * f1 / start1.x;
      final double adjustedX = (corner.x - f2).abs();
      final double f3 = (corner.x - adjustedX).abs() * (corner.y - touch.y).abs() / f1;
      touch = CurlPoint(adjustedX, (corner.y - f3).abs());
      c = controls(touch);
      control1 = c.$1;
      control2 = c.$2;
      start1 = CurlPoint(control1.x - (corner.x - control1.x) / 2, corner.y);
    }
    final CurlPoint start2 = CurlPoint(corner.x, control2.y - (corner.y - control2.y) / 2);
    final CurlPoint? end1 = _cross(touch, control1, start1, start2);
    final CurlPoint? end2 = _cross(touch, control2, start1, start2);
    if (end1 == null || end2 == null) return null;
    final CurlPoint vertex1 = CurlPoint(
      (start1.x + 2 * control1.x + end1.x) / 4,
      (2 * control1.y + start1.y + end1.y) / 4,
    );
    final CurlPoint vertex2 = CurlPoint(
      (start2.x + 2 * control2.x + end2.x) / 4,
      (2 * control2.y + start2.y + end2.y) / 4,
    );
    final double distance = math.sqrt(
      math.pow(touch.x - corner.x, 2) + math.pow(touch.y - corner.y, 2),
    );
    final double degrees =
        math.atan2(control1.x - corner.x, control2.y - corner.y) * 180.0 / math.pi;
    final CurlMirror mirror = _mirror(corner, control1, control2);
    final PageCurlFrame frame = PageCurlFrame(
      touch: touch,
      corner: corner,
      control1: control1,
      control2: control2,
      start1: start1,
      start2: start2,
      end1: end1,
      end2: end2,
      vertex1: vertex1,
      vertex2: vertex2,
      degrees: degrees,
      touchToCornerDistance: distance,
      mirror: mirror,
    );
    return frame.isValid ? frame : null;
  }

  static CurlPoint? _cross(CurlPoint p1, CurlPoint p2, CurlPoint p3, CurlPoint p4) {
    final double dx1 = p2.x - p1.x;
    final double dx2 = p4.x - p3.x;
    if (dx1.abs() < 0.0001 || dx2.abs() < 0.0001) return null;
    final double a1 = (p2.y - p1.y) / dx1;
    final double b1 = p1.y - a1 * p1.x;
    final double a2 = (p4.y - p3.y) / dx2;
    final double b2 = p3.y - a2 * p3.x;
    if ((a1 - a2).abs() < 0.0001) return null;
    final double x = (b2 - b1) / (a1 - a2);
    return CurlPoint(x, a1 * x + b1);
  }

  static CurlMirror _mirror(CurlPoint corner, CurlPoint c1, CurlPoint c2) {
    final double distance = math.max(
      math.sqrt(math.pow(corner.x - c1.x, 2) + math.pow(c2.y - corner.y, 2)),
      0.0001,
    );
    final double f8 = (corner.x - c1.x) / distance;
    final double f9 = (c2.y - corner.y) / distance;
    final double sx = 1 - 2 * f9 * f9;
    final double skew = 2 * f8 * f9;
    final double sy = 1 - 2 * f8 * f8;
    return CurlMirror(
      scaleX: sx,
      skewX: skew,
      skewY: skew,
      scaleY: sy,
      translateX: c1.x - (sx * c1.x + skew * c1.y),
      translateY: c1.y - (skew * c1.x + sy * c1.y),
    );
  }
}

/// 折页每帧用到的路径（移植自 Legado `ReaderCurlRenderPaths`）。
class CurlRenderPaths {
  final Path front = Path();
  final Path reveal = Path();
  final Path back = Path();
  final Path frontShadowHorizontal = Path();
  final Path frontShadowVertical = Path();
  final Float64List mirror = Float64List(16);

  CurlRenderPaths update(PageCurlFrame frame, double width, double height) {
    final bool reverse = (frame.corner.x == 0 && frame.corner.y == height) ||
        (frame.corner.x == width && frame.corner.y == 0);
    final double angle = reverse
        ? math.pi / 4 - math.atan2(frame.control1.y - frame.touch.y, frame.touch.x - frame.control1.x)
        : math.pi / 4 - math.atan2(frame.touch.y - frame.control1.y, frame.touch.x - frame.control1.x);
    final double shadowX = frame.touch.x + 25 * 1.414 * math.cos(angle);
    final double shadowY = frame.touch.y +
        (reverse ? 1 : -1) * 25 * 1.414 * math.sin(angle);
    front
      ..reset()
      ..moveTo(frame.start1.x, frame.start1.y)
      ..quadraticBezierTo(frame.control1.x, frame.control1.y, frame.end1.x, frame.end1.y)
      ..lineTo(frame.touch.x, frame.touch.y)
      ..lineTo(frame.end2.x, frame.end2.y)
      ..quadraticBezierTo(frame.control2.x, frame.control2.y, frame.start2.x, frame.start2.y)
      ..lineTo(frame.corner.x, frame.corner.y)
      ..close();
    reveal
      ..reset()
      ..moveTo(frame.start1.x, frame.start1.y)
      ..lineTo(frame.vertex1.x, frame.vertex1.y)
      ..lineTo(frame.vertex2.x, frame.vertex2.y)
      ..lineTo(frame.start2.x, frame.start2.y)
      ..lineTo(frame.corner.x, frame.corner.y)
      ..close();
    back
      ..reset()
      ..moveTo(frame.vertex2.x, frame.vertex2.y)
      ..lineTo(frame.vertex1.x, frame.vertex1.y)
      ..lineTo(frame.end1.x, frame.end1.y)
      ..lineTo(frame.touch.x, frame.touch.y)
      ..lineTo(frame.end2.x, frame.end2.y)
      ..close();
    frontShadowHorizontal
      ..reset()
      ..moveTo(shadowX, shadowY)
      ..lineTo(frame.touch.x, frame.touch.y)
      ..lineTo(frame.control1.x, frame.control1.y)
      ..lineTo(frame.start1.x, frame.start1.y)
      ..close();
    frontShadowVertical
      ..reset()
      ..moveTo(shadowX, shadowY)
      ..lineTo(frame.touch.x, frame.touch.y)
      ..lineTo(frame.control2.x, frame.control2.y)
      ..lineTo(frame.start2.x, frame.start2.y)
      ..close();
    final CurlMirror m = frame.mirror;
    mirror[0] = m.scaleX;
    mirror[1] = m.skewY;
    mirror[2] = 0;
    mirror[3] = 0;
    mirror[4] = m.skewX;
    mirror[5] = m.scaleY;
    mirror[6] = 0;
    mirror[7] = 0;
    mirror[8] = 0;
    mirror[9] = 0;
    mirror[10] = 1;
    mirror[11] = 0;
    mirror[12] = m.translateX;
    mirror[13] = m.translateY;
    mirror[14] = 0;
    mirror[15] = 1;
    return this;
  }
}

/// 折页绘制：按 Legado `SimulationPageStack` 的顺序画底页 / 露出页 / 折页背面 / 阴影。
class CurlPagePainter extends CustomPainter {
  CurlPagePainter({
    required this.frame,
    required this.base,
    required this.reveal,
    required this.background,
    this.paths,
  });

  final PageCurlFrame? frame;

  /// 正在翻起的这一页（当前页）的位图快照。
  final ui.Image? base;

  /// 折页下方露出的下一页的位图快照。
  final ui.Image? reveal;

  /// 纸背底色。
  final Color background;

  final CurlRenderPaths? paths;

  @override
  void paint(Canvas canvas, Size size) {
    final Size pageSize = Size(size.width, size.height);
    final PageCurlFrame? f = frame;
    final Paint imagePaint = Paint()..filterQuality = FilterQuality.low;
    if (f == null) {
      // 几何退化：按 Legado 的兜底只画底页。
      if (base != null) canvas.drawImage(base!, Offset.zero, imagePaint);
      if (reveal != null) canvas.drawImage(reveal!, Offset.zero, imagePaint);
      return;
    }
    final CurlRenderPaths p =
        (paths ?? CurlRenderPaths()).update(f, size.width, size.height);
    // 底页（正在翻起的当前页）
    if (base != null) canvas.drawImage(base!, Offset.zero, imagePaint);
    // 折页下方露出的下一页
    if (reveal != null) {
      canvas.save();
      canvas.clipPath(p.front);
      canvas.clipPath(p.reveal);
      canvas.drawImage(reveal!, Offset.zero, imagePaint);
      _drawBackShadow(canvas, f, size);
      canvas.restore();
    }
    // 翻起页背面（镜像的当前页）+ 折缝阴影
    canvas.save();
    canvas.clipPath(p.front);
    canvas.clipPath(p.back);
    canvas.drawRect(Offset.zero & pageSize, Paint()..color = background);
    if (base != null) {
      canvas.save();
      canvas.transform(p.mirror);
      canvas.clipRect(Offset.zero & pageSize);
      canvas.drawImage(base!, Offset.zero, imagePaint);
      canvas.restore();
    }
    _drawFolderShadow(canvas, f, size);
    canvas.restore();
    _drawFrontShadows(canvas, f, p, size);
  }

  bool _isReverse(PageCurlFrame f, Size size) {
    return (f.corner.x == 0 && f.corner.y == size.height) ||
        (f.corner.x == size.width && f.corner.y == 0);
  }

  void _drawBackShadow(Canvas canvas, PageCurlFrame f, Size size) {
    final bool reverse = _isReverse(f, size);
    final double shadowWidth = f.touchToCornerDistance / 4;
    final double left = reverse ? f.start1.x : f.start1.x - shadowWidth;
    final double right = reverse ? f.start1.x + shadowWidth : f.start1.x;
    if (right <= left) return;
    final double diagonal =
        math.sqrt(size.width * size.width + size.height * size.height);
    final Color dark = Color(CurlVisualPolicy.backShadowDarkArgb);
    canvas.save();
    canvas.translate(f.start1.x, f.start1.y);
    canvas.rotate(f.degrees * math.pi / 180);
    canvas.translate(-f.start1.x, -f.start1.y);
    final Paint paint = Paint()
      ..shader = ui.Gradient.linear(
        Offset(left, 0),
        Offset(right, 0),
        reverse ? <Color>[dark, const Color(0x00000000)] : <Color>[const Color(0x00000000), dark],
      );
    canvas.drawRect(Rect.fromLTWH(left, f.start1.y, right - left, diagonal), paint);
    canvas.restore();
  }

  void _drawFolderShadow(Canvas canvas, PageCurlFrame f, Size size) {
    final double width = math.max(
      math.min((f.start1.x - f.control1.x).abs() / 2, (f.start2.y - f.control2.y).abs() / 2),
      1.0,
    );
    final bool reverse = _isReverse(f, size);
    final double left = reverse ? f.start1.x - 1 : f.start1.x - width - 1;
    final double right = reverse ? f.start1.x + width + 1 : f.start1.x + 1;
    final double diagonal =
        math.sqrt(size.width * size.width + size.height * size.height);
    final Color dark = Color(CurlVisualPolicy.folderShadowDarkArgb);
    canvas.save();
    canvas.translate(f.start1.x, f.start1.y);
    canvas.rotate(f.degrees * math.pi / 180);
    canvas.translate(-f.start1.x, -f.start1.y);
    final Paint paint = Paint()
      ..shader = ui.Gradient.linear(
        Offset(left, 0),
        Offset(right, 0),
        reverse ? <Color>[const Color(0x00000000), dark] : <Color>[dark, const Color(0x00000000)],
      );
    canvas.drawRect(Rect.fromLTWH(left, f.start1.y, right - left, diagonal), paint);
    canvas.restore();
  }

  void _drawFrontShadows(Canvas canvas, PageCurlFrame f, CurlRenderPaths p, Size size) {
    final bool reverse = _isReverse(f, size);
    final double diagonal =
        math.sqrt(size.width * size.width + size.height * size.height);
    final Color dark = Color(CurlVisualPolicy.frontShadowDarkArgb);
    final Rect pageRect = Offset.zero & size;
    final Path outside = Path.combine(
      PathOperation.difference,
      Path()..addRect(pageRect),
      p.front,
    );
    canvas.save();
    canvas.clipPath(outside);
    // 横向阴影
    canvas.save();
    canvas.clipPath(p.frontShadowHorizontal);
    {
      final double left = reverse ? f.control1.x : f.control1.x - 25;
      final double right = reverse ? f.control1.x + 25 : f.control1.x + 1;
      final double rotation =
          math.atan2(f.touch.x - f.control1.x, f.control1.y - f.touch.y) * 180 / math.pi;
      canvas.save();
      canvas.translate(f.control1.x, f.control1.y);
      canvas.rotate(rotation * math.pi / 180);
      canvas.translate(-f.control1.x, -f.control1.y);
      final Paint paint = Paint()
        ..shader = ui.Gradient.linear(
          Offset(left, 0),
          Offset(right, 0),
          reverse ? <Color>[dark, const Color(0x00000000)] : <Color>[const Color(0x00000000), dark],
        );
      canvas.drawRect(Rect.fromLTWH(left, f.control1.y - diagonal, right - left, diagonal), paint);
      canvas.restore();
    }
    canvas.restore();
    // 纵向阴影
    canvas.save();
    canvas.clipPath(p.frontShadowVertical);
    {
      final double top = reverse ? f.control2.y : f.control2.y - 25;
      final double bottom = reverse ? f.control2.y + 25 : f.control2.y + 1;
      final double rotation =
          math.atan2(f.control2.y - f.touch.y, f.control2.x - f.touch.x) * 180 / math.pi;
      final double adjustedY = f.control2.y < 0 ? f.control2.y - size.height : f.control2.y;
      final double hmg = math.sqrt(f.control2.x * f.control2.x + adjustedY * adjustedY);
      final double left =
          hmg > diagonal ? f.control2.x - 25 - hmg : f.control2.x - diagonal;
      final double right = hmg > diagonal ? f.control2.x + diagonal - hmg : f.control2.x;
      canvas.save();
      canvas.translate(f.control2.x, f.control2.y);
      canvas.rotate(rotation * math.pi / 180);
      canvas.translate(-f.control2.x, -f.control2.y);
      final Paint paint = Paint()
        ..shader = ui.Gradient.linear(
          Offset(0, top),
          Offset(0, bottom),
          reverse ? <Color>[dark, const Color(0x00000000)] : <Color>[const Color(0x00000000), dark],
        );
      canvas.drawRect(Rect.fromLTWH(left, top, right - left, bottom - top), paint);
      canvas.restore();
    }
    canvas.restore();
    canvas.restore();
  }

  @override
  bool shouldRepaint(CurlPagePainter oldDelegate) {
    return oldDelegate.frame != frame ||
        oldDelegate.base != base ||
        oldDelegate.reveal != reveal ||
        oldDelegate.background != background;
  }
}
