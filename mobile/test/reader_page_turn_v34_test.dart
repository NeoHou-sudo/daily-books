import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Widget _harness(Widget child) {
  return MaterialApp(
    home: Scaffold(body: SizedBox(width: 320, height: 480, child: child)),
  );
}

void main() {
  group('仿真翻页（折角）', () {
    testWidgets('仿真翻页不崩：过渡中新旧两页都在，播完只剩新页', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.simulation,
            pageId: page,
            background: const Color(0xFFF6F0E4),
          );
        }),
      ));
      expect(find.text('第 1 页'), findsOneWidget);
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 60));
      // 过渡中：旧页与折角覆盖的新页都在树上。
      expect(find.text('第 1 页'), findsOneWidget);
      expect(find.text('第 2 页'), findsOneWidget);
      // 折角由 CustomPaint 绘制，过渡中应能找到一个 CustomPaint。
      expect(find.byType(CustomPaint), findsWidgets);
      await tester.pump(const Duration(milliseconds: 500));
      expect(find.text('第 1 页'), findsNothing);
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('仿真翻页往前翻（direction = -1）也不崩', (WidgetTester tester) async {
      int page = 2;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.simulation,
            pageId: page,
            direction: -1,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump();
      await tester.pumpAndSettle();
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('动画时长可配：短的时长比默认更早结束', (WidgetTester tester) async {
      int page = 0;
      int turned = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.simulation,
            pageId: page,
            duration: const Duration(milliseconds: 150),
            onPageTurned: () => turned++,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump();
      expect(turned, 0);
      await tester.pump(const Duration(milliseconds: 200));
      expect(turned, 1);
    });

    test('默认动画时长与翻页方式匹配', () {
      expect(PageTurnPage.defaultDuration(ReaderPageTurn.cover),
          const Duration(milliseconds: 320));
      expect(PageTurnPage.defaultDuration(ReaderPageTurn.simulation),
          const Duration(milliseconds: 340));
    });

    test('降级阈值是连续的 3 帧超过 24ms', () {
      expect(degradeFrameThresholdFrames, 3);
      expect(degradeFrameMilliseconds, 24);
    });
  });

  group('字重', () {
    testWidgets('字重（粗体 / 细体）作用到正文样式', (WidgetTester tester) async {
      final ReaderConfig bold = ReaderConfig()..fontWeight = ReaderFontWeight.bold;
      final ReaderConfig light = ReaderConfig()..fontWeight = ReaderFontWeight.light;
      await tester.pumpWidget(_harness(
        ReaderText(
          text: '同一段话',
          style: const TextStyle(fontSize: 16),
          config: bold,
          paraSpacing: 0,
        ),
      ));
      final Text boldText = tester.widget<Text>(find.byType(Text));
      expect(boldText.style?.fontWeight, FontWeight.w700);

      await tester.pumpWidget(_harness(
        ReaderText(
          text: '同一段话',
          style: const TextStyle(fontSize: 16),
          config: light,
          paraSpacing: 0,
        ),
      ));
      final Text lightText = tester.widget<Text>(find.byType(Text));
      expect(lightText.style?.fontWeight, FontWeight.w300);
    });

    test('字重取值', () {
      expect(fontWeightFor(ReaderFontWeight.normal), FontWeight.w400);
      expect(fontWeightFor(ReaderFontWeight.bold), FontWeight.w700);
      expect(fontWeightFor(ReaderFontWeight.light), FontWeight.w300);
      expect(ReaderFontWeight.byId(1), ReaderFontWeight.bold);
      expect(ReaderFontWeight.byId(99), ReaderFontWeight.normal);
    });
  });

  group('翻页方式枚举', () {
    test('五种可选 + 淡入淡出，仿真按 id 解析', () {
      expect(ReaderPageTurn.byId('simulation'), ReaderPageTurn.simulation);
      expect(ReaderPageTurn.byId('unknown'), ReaderPageTurn.cover);
      expect(ReaderPageTurn.simulation.usesScroll, isFalse);
      expect(ReaderPageTurn.scroll.usesScroll, isTrue);
      expect(ReaderPageTurn.values.length, 6);
    });
  });
}