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
  });
}