import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:daily_books/screens/home_shell.dart';

void main() {
  testWidgets('胶囊底栏：选中高亮占满整格（约胶囊宽 1/3），不再是小白药丸',
      (WidgetTester tester) async {
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        bottomNavigationBar: FloatingTabBar(index: 1, onSelect: (_) {}),
      ),
    ));
    await tester.pumpAndSettle();

    // 胶囊本体（66 高、圆角 33）。
    final Finder capsule = find.byWidgetPredicate((Widget w) =>
        w is Container &&
        w.constraints?.maxHeight == 66 &&
        w.decoration is BoxDecoration);
    expect(capsule, findsOneWidget);
    final double capsuleWidth = tester.getSize(capsule).width;

    // 高亮块：底色为 kPrimary 半透明。
    final Finder highlight = find.byWidgetPredicate((Widget w) {
      if (w is! AnimatedContainer) return false;
      final Decoration? d = w.decoration;
      if (d is! BoxDecoration) return false;
      final Color? c = d.color;
      return c != null && c.a > 0 && c != Colors.transparent;
    });
    expect(highlight, findsOneWidget);
    final double highlightWidth = tester.getSize(highlight).width;

    // 整格 ≈ 1/3 胶囊宽（允许内边距误差），且明显大于旧版的 24%。
    final double ratio = highlightWidth / capsuleWidth;
    expect(ratio, greaterThan(0.28));
    expect(ratio, lessThan(0.36));

    // 三个 tab 均分，选中项在中间。
    final double center = tester.getCenter(highlight).dx;
    final double capsuleCenter = tester.getCenter(capsule).dx;
    expect((center - capsuleCenter).abs(), lessThan(1.0));

    // 图标 24、文字 11。
    final Icon icon = tester.widget<Icon>(find.byType(Icon).at(1));
    expect(icon.size, 24);
    final Text label = tester.widget<Text>(find.text('推荐'));
    expect(label.style?.fontSize, 11);
  });
}
