import 'dart:async';

import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_settings_sheet.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

Widget _harness(Widget child) {
  return MaterialApp(
    home: Scaffold(body: SizedBox(width: 320, height: 480, child: child)),
  );
}

void main() {
  group('翻页方式', () {
    testWidgets('无动画：页码变化立即显示新页', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.none,
            pageId: page,
          );
        }),
      ));
      expect(find.text('第 1 页'), findsOneWidget);
      page = 1;
      set(() {});
      await tester.pump();
      expect(find.text('第 2 页'), findsOneWidget);
      expect(find.text('第 1 页'), findsNothing);
    });

    testWidgets('淡入淡出：过渡期间新旧两页同时存在，结束后只剩新页', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.fade,
            pageId: page,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 60));
      // 过渡中：两页都在树上。
      expect(find.text('第 1 页'), findsOneWidget);
      expect(find.text('第 2 页'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('第 1 页'), findsNothing);
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('覆盖：过渡中旧页在下、新页在上；结束后只剩新页', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.cover,
            pageId: page,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 80));
      expect(find.text('第 1 页'), findsOneWidget);
      expect(find.text('第 2 页'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('第 1 页'), findsNothing);
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('滑动：过渡中旧页与新页都在树上', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.swipe,
            pageId: page,
          );
        }),
      ));
      page = 2;
      set(() {});
      await tester.pump(const Duration(milliseconds: 80));
      expect(find.text('第 1 页'), findsOneWidget);
      expect(find.text('第 3 页'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 400));
      expect(find.text('第 1 页'), findsNothing);
      expect(find.text('第 3 页'), findsOneWidget);
    });

    testWidgets('翻页动画结束后回调 onPageTurned', (WidgetTester tester) async {
      int page = 0;
      int turned = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.cover,
            pageId: page,
            onPageTurned: () => turned++,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump();
      expect(turned, 0);
      await tester.pump(const Duration(milliseconds: 400));
      expect(turned, 1);
    });

    testWidgets('页码不变时重建不触发翻页动画', (WidgetTester tester) async {
      int page = 0;
      int turns = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.cover,
            pageId: page,
            onPageTurned: () => turns++,
          );
        }),
      ));
      // 同页码、同内容重建几次，不应产生翻页。
      set(() {});
      await tester.pump();
      set(() {});
      await tester.pump();
      expect(turns, 0);
      // 换页才播一次动画。
      page = 1;
      set(() {});
      await tester.pumpAndSettle();
      expect(turns, 1);
    });
  });

  group('翻页不透明度与连翻', () {
    testWidgets('每页自带底色：过渡中新旧两页都是不透明的', (WidgetTester tester) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.cover,
            pageId: page,
            background: const Color(0xFFF6F0E4),
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 60));
      final Iterable<ColoredBox> boxes = tester.widgetList<ColoredBox>(
        find.byWidgetPredicate((Widget w) =>
            w is ColoredBox && w.color == const Color(0xFFF6F0E4)),
      );
      // 旧页 + 新页，各一层底色（重影就是「没有底色」造成的）。
      expect(boxes.length, greaterThanOrEqualTo(2));
    });

    testWidgets('动画没播完就连翻两页：不丢翻页，最终停在新页', (WidgetTester tester) async {
      int page = 0;
      int turned = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.swipe,
            pageId: page,
            onPageTurned: () => turned++,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 40));
      // 第一段动画还在播时再翻一页。
      page = 2;
      set(() {});
      await tester.pump(const Duration(milliseconds: 40));
      expect(find.text('第 3 页'), findsOneWidget);
      await tester.pumpAndSettle();
      expect(find.text('第 3 页'), findsOneWidget);
      expect(find.text('第 2 页'), findsNothing);
      expect(turned, greaterThanOrEqualTo(1));
    });

    testWidgets('往前翻时新页从左进（方向参数生效）', (WidgetTester tester) async {
      int page = 5;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.swipe,
            pageId: page,
            direction: -1,
          );
        }),
      ));
      page = 4;
      set(() {});
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 60));
      // 过渡中：旧页（第 6 页）向右移出，新页（第 5 页）从左边进。
      final Offset oldPos = tester.getCenter(find.text('第 6 页'));
      final Offset newPos = tester.getCenter(find.text('第 5 页'));
      expect(oldPos.dx, greaterThan(160));
      expect(newPos.dx, lessThan(160));
      await tester.pumpAndSettle();
      expect(find.text('第 5 页'), findsOneWidget);
    });
  });

  group('ReaderText 排版', () {
    testWidgets('首行缩进与段距生效', (WidgetTester tester) async {
      final ReaderConfig config = ReaderConfig()
        ..firstLineIndent = 2
        ..paragraphSpacing = 12
        ..alignment = ReaderAlign.justify;
      await tester.pumpWidget(_harness(
        ReaderText(
          text: '第一段内容\n第二段内容',
          style: const TextStyle(fontSize: 16),
          config: config,
          paraSpacing: 12,
        ),
      ));
      // 两段各自成块，首段前缀了两个空格（缩进）。
      expect(find.byType(Text), findsNWidgets(2));
      final Text first = tester.widget<Text>(find.byType(Text).first);
      expect(first.data, startsWith('  第一段内容'));
      expect(find.byType(Padding), findsWidgets);
      expect(config.firstLineIndent, 2);
    });

    testWidgets('听书高亮按「段」换字色，不会把整页都染色', (WidgetTester tester) async {
      const String text = '第一段内容\n第二段正在朗读\n第三段内容';
      final ReaderConfig config = ReaderConfig()..firstLineIndent = 0;
      // 第二段的区间：'第一段内容\n' 是 6 个字符，第二段 7 个字。
      await tester.pumpWidget(_harness(
        ReaderText(
          text: text,
          style: const TextStyle(fontSize: 16),
          config: config,
          paraSpacing: 8,
          highlight: const TtsHighlight(start: 6, end: 13),
        ),
      ));
      final Iterable<Text> texts = tester.widgetList<Text>(find.byType(Text));
      // 只有第二段用 Text.rich 画了强调色；第一、三段是普通 Text。
      final List<Text> rich =
          texts.where((Text t) => t.textSpan != null).toList();
      expect(rich.length, 1, reason: '只有正在朗读的那一段换字色');
      final List<TextSpan> spans =
          (rich.single.textSpan! as TextSpan).children!.cast<TextSpan>();
      final TextSpan colored =
          spans.firstWhere((TextSpan sp) => sp.style?.color != null);
      expect(colored.text, '第二段正在朗读');
    });
  });
}