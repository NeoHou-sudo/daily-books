// 折页几何单测：逐条移植自开源阅读（Legado）的 PageCurlGeometryTest.kt。
// 来源：https://github.com/HapeLee/legado-with-MD3 （GPL-3.0，见仓库 NOTICE）。
import 'dart:math' as math;

import 'package:daily_books/reader/legado_curl.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('阴影峰值颜色与 Legado 一致（峰值调轻后的三组色）', () {
    expect(CurlVisualPolicy.backShadowDarkArgb, 0x99111111);
    expect(CurlVisualPolicy.frontShadowDarkArgb, 0x4D111111);
    expect(CurlVisualPolicy.folderShadowDarkArgb, 0x73333333);
  });

  test('按触点选角并产出合法的贝塞尔折页', () {
    final PageCurlFrame? frame =
        PageCurlGeometry.calculate(1080, 1920, 800, 1400);
    expect(frame, isNotNull);
    expect(frame!.corner, const CurlPoint(1080, 1920));
    expect(frame.isValid, isTrue);
    expect(frame.touchToCornerDistance, greaterThan(0));
  });

  test('镜像矩阵的线性部分是一个反射（行列式 = -1）', () {
    final PageCurlFrame? frame =
        PageCurlGeometry.calculate(1080, 1920, 700, 1300);
    expect(frame, isNotNull);
    final CurlMirror mirror = frame!.mirror;
    final double determinant =
        mirror.scaleX * mirror.scaleY - mirror.skewX * mirror.skewY;
    expect(determinant, moreOrLessEquals(-1, epsilon: 0.001));
  });

  test('视口非法时没有折页', () {
    expect(PageCurlGeometry.calculate(0, 1920, 1, 1), isNull);
  });

  test('旧版中间区段选稳定的折角', () {
    const double height = 900;
    expect(
      CurlTouchPolicy.dragY(CurlDirection.previous, 100, 120, height),
      height,
    );
    expect(CurlTouchPolicy.dragY(CurlDirection.next, 350, 430, height), 1);
    expect(
      CurlTouchPolicy.dragY(CurlDirection.next, 500, 430, height),
      height,
    );
    expect(CurlTouchPolicy.dragY(CurlDirection.next, 100, 100, height), 100);
  });

  test('点按翻页的纵向锚点与旧版一致', () {
    expect(
      CurlTouchPolicy.programmaticY(CurlDirection.previous, 20, 900),
      900,
    );
    expect(CurlTouchPolicy.programmaticY(CurlDirection.next, 200, 900), 1);
    expect(
      CurlTouchPolicy.programmaticY(CurlDirection.next, 700, 900),
      moreOrLessEquals(810),
    );
  });

  test('点按翻页的横向锚点与旧版一致', () {
    expect(CurlTouchPolicy.programmaticX(CurlDirection.previous, 1000), 0);
    expect(CurlTouchPolicy.programmaticX(CurlDirection.next, 1000), 900);
  });

  test('收尾跨过视口边界', () {
    expect(CurlTouchPolicy.settledX(CurlDirection.previous, true, 1000), 1000);
    expect(CurlTouchPolicy.settledX(CurlDirection.previous, false, 1000), -1000);
    expect(CurlTouchPolicy.settledX(CurlDirection.next, true, 1000), -1000);
    expect(CurlTouchPolicy.settledX(CurlDirection.next, false, 1000), 1000);
  });

  test('触点送出页外后几何继续跟随，折页边缘滑出左缘', () {
    const CurlPoint corner = CurlPoint(1080, 1920);
    final PageCurlFrame near =
        PageCurlGeometry.calculate(1080, 1920, -270, 1919, lockedCorner: corner)!;
    final PageCurlFrame beyond =
        PageCurlGeometry.calculate(1080, 1920, -540, 1919, lockedCorner: corner)!;
    expect(beyond.touch.x, moreOrLessEquals(-540));
    expect(beyond.isValid, isTrue);
    expect(beyond.start1.x, lessThan(near.start1.x));
    expect(beyond.start1.x, lessThan(0));
  });

  test('页内触点收敛到 0.1 边界，页外触点放行', () {
    expect(
      PageCurlGeometry.calculate(1080, 1920, 0, 1919,
              lockedCorner: const CurlPoint(1080, 1920))!
          .touch
          .x,
      moreOrLessEquals(0.1),
    );
    final PageCurlFrame topExit = PageCurlGeometry.calculate(
      1080,
      1920,
      -540,
      1,
      lockedCorner: const CurlPoint(1080, 0),
    )!;
    expect(topExit.isValid, isTrue);
    expect(topExit.start1.x, lessThan(0));
  });

  test('收尾时长按剩余折页距离折算', () {
    expect(CurlTouchPolicy.settleDurationMillis(900, -1000, 1000), 684);
    expect(CurlTouchPolicy.settleDurationMillis(0, 1000, 1000), 360);
    expect(CurlTouchPolicy.settleDurationMillis(1000, 1000, 1000), 0);
  });

  test('折页起点离开角落一小段，收尾不会停在退化帧', () {
    expect(CurlTouchPolicy.dragX(CurlDirection.next, 999, 1000), 960);
    expect(CurlTouchPolicy.dragX(CurlDirection.previous, 1, 1000), 40);
    expect(CurlTouchPolicy.settleDurationMillis(999, 1000, 1000), 90);
  });

  test('收尾下限跟着基准时长走（基准的 25%）', () {
    expect(CurlTouchPolicy.settleDurationMillis(999, 1000, 1000), 90);
    expect(
      CurlTouchPolicy.settleDurationMillis(999, 1000, 1000, base: 240),
      60,
    );
    expect(
      CurlTouchPolicy.settleDurationMillis(999, 1000, 1000, base: 540),
      135,
    );
  });

  test('角度用 atan2 算，和 Kotlin 版一致', () {
    final PageCurlFrame? frame =
        PageCurlGeometry.calculate(1080, 1920, 800, 1400);
    expect(frame!.degrees.isFinite, isTrue);
    expect(math.tan(frame.degrees * math.pi / 180).isFinite, isTrue);
  });
}
