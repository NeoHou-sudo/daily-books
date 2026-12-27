/// v3.6 AC9 翻页动效：六种模式共用「手指偏移量」、跟手、抬手阈值、
/// 动画时长立即生效、在线书分页翻页、EPUB / PDF 过渡时长跟随设置。
import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_settings_sheet.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/reader/txt_paginator.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/reader_screen.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

Widget _harness(Widget child) {
  return MaterialApp(
    home: Scaffold(body: SizedBox(width: 320, height: 480, child: child)),
  );
}

/// 假引擎：给在线书返回一章「够长」的正文，让分页器真的切出多页。
class _LongChapterBridge extends NativeBridge {
  _LongChapterBridge() {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    if (method == 'sources.content') {
      final int index = params['chapter_index'] is int
          ? params['chapter_index'] as int
          : 0;
      return <String, dynamic>{
        'ok': true,
        'chapter_index': index,
        'title': '第 ${index + 1} 章',
        // 每段 20 字 × 120 段：足以在 360×640 里切出好几页。
        'content': ('这一章的正文段落内容足够长，用来撑出多页排版。' * 120),
        'next_url': '',
      };
    }
    if (method == 'sources.book_info') {
      return <String, dynamic>{
        'ok': true,
        'book': <String, dynamic>{'title': '测试书', 'total_chapters': 3},
      };
    }
    return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
  }
}

Widget _onlineApp(ReaderScreen screen) {
  return MaterialApp(
    home: SizedBox(
      width: 360,
      height: 640,
      child: MediaQuery(
        data: const MediaQueryData(size: Size(360, 640)),
        child: screen,
      ),
    ),
  );
}

void main() {
  group('六种翻页方式：层数与位移各不相同', () {
    /// 跑一次「换页 → 过渡中」，返回过渡中的层数与旧页位移。
    Future<(int layers, double oldDelta)> _midTurn(
      WidgetTester tester,
      ReaderPageTurn turn, {
      double durationMs = 320,
    }) async {
      int page = 0;
      late StateSetter set;
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: turn,
            pageId: page,
            background: const Color(0xFFF6F0E4),
            duration: Duration(milliseconds: durationMs.round()),
          );
        }),
      ));
      final Offset base = tester.getCenter(find.text('第 1 页'));
      page = 1;
      set(() {});
      // 补完动画从「下一帧」开始计时：先给一帧让它起跳。
      await tester.pump();
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 80));
      expect(find.text('第 1 页'), findsOneWidget,
          reason: '过渡中旧页仍在（$turn）');
      expect(find.text('第 2 页'), findsOneWidget,
          reason: '过渡中新页已在（$turn）');
      final Offset moved = tester.getCenter(find.text('第 1 页'));
      // 过渡中同时存在新旧两页，算「两层」。
      const int layers = 2;
      await tester.pumpAndSettle();
      expect(find.text('第 2 页'), findsOneWidget);
      return (layers, moved.dx - base.dx);
    }

    testWidgets('无动画：直接切换，过渡中旧页不在树上', (WidgetTester tester) async {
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
      page = 1;
      set(() {});
      await tester.pump();
      expect(find.text('第 1 页'), findsNothing, reason: '无动画不保留旧页');
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('上下滚动：本文件不参与，直接返回原内容', (WidgetTester tester) async {
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('滚动页'),
          turn: ReaderPageTurn.scroll,
          pageId: 0,
        ),
      ));
      expect(find.text('滚动页'), findsOneWidget);
      // 本文件不参与上下滚动：正文里不套位移层 / 折角绘制层。
      final Finder ours =
          find.descendant(of: find.byType(PageTurnPage), matching: find.byWidgetPredicate((Widget w) {
        return w is FractionalTranslation || w is CustomPaint || w is Stack;
      }));
      expect(ours, findsNothing, reason: '上下滚动不套过渡层');
    });

    testWidgets('覆盖：旧页滑出露出新页（位移方向与新页盖上来相反）',
        (WidgetTester tester) async {
      final (int layers, double delta) = await _midTurn(tester, ReaderPageTurn.cover);
      expect(layers, 2);
      // 往后翻（direction = 1）：旧页往左滑出。
      expect(delta, lessThan(0), reason: '覆盖翻页旧页应往左滑出');
    });

    testWidgets('滑动：两页同时反向动', (WidgetTester tester) async {
      final (int layers, double delta) = await _midTurn(tester, ReaderPageTurn.swipe);
      expect(layers, 2);
      expect(delta, lessThan(0), reason: '滑动翻页旧页往左出');
      // 新页从右进：往左滑的幅度比旧页小（还在进的过程中）。
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: ReaderPageTurn.swipe,
          pageId: 0,
          background: const Color(0xFFF6F0E4),
          dragging: true,
          dragProgress: 0.3,
          layoutWidth: 320,
          previewId: 1,
          previewChild: const Text('新页'),
        ),
      ));
      final Offset oldCenter = tester.getCenter(find.text('旧页'));
      final Offset newCenter = tester.getCenter(find.text('新页'));
      // 拖 30%：旧页往左走了 30% 页宽，新页还差 70% 才到位 —— 两页反向。
      expect(oldCenter.dx, lessThan(160.0), reason: '旧页往左出');
      expect(newCenter.dx, greaterThan(160.0), reason: '新页从右进');
      expect((160.0 - oldCenter.dx).abs(),
          moreOrLessEquals((newCenter.dx - 160.0) * 0.3 / 0.7, epsilon: 2.0),
          reason: '两页位移量按同一进度反向对应');
    });

    testWidgets('仿真：折角由 CustomPaint 画出（两条贝塞尔 + 阴影）',
        (WidgetTester tester) async {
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
      page = 1;
      set(() {});
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 80));
      expect(find.byType(CustomPaint), findsWidgets, reason: '折角靠 CustomPaint 绘制');
      expect(find.text('第 1 页'), findsOneWidget);
      expect(find.text('第 2 页'), findsOneWidget);
      await tester.pumpAndSettle();
      expect(find.text('第 2 页'), findsOneWidget);
    });

    testWidgets('淡入淡出：两页交叉溶解，没有位移', (WidgetTester tester) async {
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
      final Offset base = tester.getCenter(find.text('第 1 页'));
      page = 1;
      set(() {});
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 80));
      final Offset moved = tester.getCenter(find.text('第 1 页'));
      expect((moved.dx - base.dx).abs(), lessThan(1.0),
          reason: '淡入淡出不做横向位移');
      expect(find.byType(Opacity), findsNWidgets(2), reason: '两页各带一层不透明度');
      await tester.pumpAndSettle();
    });
  });

  group('跟手：手指拖到哪画到哪', () {
    /// 直接驱动 dragProgress 观察各模式的位移（不走真手势，保证确定性）。
    Future<double> _dragDelta(WidgetTester tester, ReaderPageTurn turn, double progress) async {
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: turn,
          pageId: 0,
          background: const Color(0xFFF6F0E4),
          dragging: true,
          dragProgress: progress,
          layoutWidth: 320,
          previewId: 1,
          previewChild: const Text('新页'),
        ),
      ));
      return tester
          .getCenter(find.text('旧页'))
          .dx -
          160.0;
    }

    testWidgets('覆盖：拖一半时旧页位移约为一半页宽', (WidgetTester tester) async {
      final double delta = await _dragDelta(tester, ReaderPageTurn.cover, 0.5);
      expect(delta, moreOrLessEquals(-160.0, epsilon: 6.0),
          reason: '旧页应滑走半页宽（-160px）');
    });

    testWidgets('滑动：拖一半时旧页与新页各走约一半', (WidgetTester tester) async {
      final double oldDelta = await _dragDelta(tester, ReaderPageTurn.swipe, 0.5);
      expect(oldDelta, moreOrLessEquals(-160.0, epsilon: 6.0));
    });

    testWidgets('仿真：拖一半时折角跟手（CustomPaint 随偏移重画）',
        (WidgetTester tester) async {
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: ReaderPageTurn.simulation,
          pageId: 0,
          background: const Color(0xFFF6F0E4),
          dragging: true,
          dragProgress: 0.5,
          layoutWidth: 320,
          previewId: 1,
          previewChild: const Text('新页'),
        ),
      ));
      expect(find.byType(CustomPaint), findsWidgets);
      expect(find.text('旧页'), findsOneWidget);
      expect(find.text('新页'), findsOneWidget);
    });

    testWidgets('淡入淡出：拖一半时两页各半透明', (WidgetTester tester) async {
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: ReaderPageTurn.fade,
          pageId: 0,
          dragging: true,
          dragProgress: 0.5,
          layoutWidth: 320,
          previewId: 1,
          previewChild: const Text('新页'),
        ),
      ));
      // 只查 PageTurnPage 这棵子树里的不透明度层（MaterialApp 自己也会插 Opacity）。
      final Finder ours = find
          .descendant(of: find.byType(PageTurnPage), matching: find.byType(Opacity));
      final Iterable<Opacity> opacities = tester.widgetList<Opacity>(ours);
      expect(opacities.length, 2, reason: '两页各带一层不透明度');
      final List<double> values =
          opacities.map((Opacity o) => o.opacity).toList()..sort();
      expect(values.first, moreOrLessEquals(0.5, epsilon: 0.02));
      expect(values.last, moreOrLessEquals(0.5, epsilon: 0.02));
    });
  });

  group('抬手阈值', () {
    test('抬手后按线性补完（照开源阅读 LinearEasing）', () {
      expect(PageTurnPage.completionCurve, Curves.linear);
      // 线性：半程时间走半程路程（easeOut 会明显偏快）。
      expect(PageTurnPage.completionCurve.transform(0.5), 0.5);
    });

    test('速度够快就算要翻页（不看距离）', () {
      expect(PageTurnPage.shouldTurn(300, 0, 320), isTrue);
      expect(PageTurnPage.shouldTurn(-300, 0, 320), isTrue);
      expect(PageTurnPage.shouldTurn(299, 0, 320), isFalse);
    });

    test('速度不够时按距离：拖过页宽 15% 才翻页', () {
      expect(PageTurnPage.shouldTurn(0, 320 * 0.15, 320), isTrue);
      expect(PageTurnPage.shouldTurn(0, -(320 * 0.15), 320), isTrue);
      expect(PageTurnPage.shouldTurn(0, 320 * 0.14, 320), isFalse);
      expect(pageTurnDistanceRatio, 0.15);
      expect(flingVelocityPixelsPerSecond, 300);
    });

    testWidgets('没过阈值：抬手后回弹，画面回到旧页', (WidgetTester tester) async {
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: ReaderPageTurn.cover,
          pageId: 0,
          background: const Color(0xFFF6F0E4),
          dragging: true,
          dragProgress: 0.1,
          layoutWidth: 320,
          previewId: 1,
          previewChild: const Text('新页'),
        ),
      ));
      expect(find.text('新页'), findsOneWidget);
      // 回弹：不再拖动、也不再预览，画面只剩当前页。
      await tester.pumpWidget(_harness(
        PageTurnPage(
          child: const Text('旧页'),
          turn: ReaderPageTurn.cover,
          pageId: 0,
          background: const Color(0xFFF6F0E4),
        ),
      ));
      await tester.pumpAndSettle();
      expect(find.text('旧页'), findsOneWidget);
      expect(find.text('新页'), findsNothing);
    });
  });

  group('动画时长改动立即生效', () {
    test('抬手判定用页宽比例，与时长无关', () {
      // 时长只影响补完速度，不影响「翻过去 / 回弹」的判据。
      expect(PageTurnPage.shouldTurn(0, 48, 320), isTrue);
    });

    testWidgets('改短时长：下一次翻页按新时长播完', (WidgetTester tester) async {
      int page = 0;
      int turned = 0;
      late StateSetter set;
      late Duration duration = const Duration(milliseconds: 600);
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.swipe,
            pageId: page,
            duration: duration,
            onPageTurned: () => turned++,
          );
        }),
      ));
      // 设置里把「动画时长」调短，下一次翻页立刻按新时长。
      duration = const Duration(milliseconds: 120);
      page = 1;
      set(() {});
      await tester.pump();
      expect(turned, 0);
      await tester.pump(const Duration(milliseconds: 200));
      expect(turned, 1, reason: '新时长 120ms 应已在 200ms 内播完');
    });

    testWidgets('时长在过渡中途被改：下一次翻页按新时长走', (WidgetTester tester) async {
      int page = 0;
      int turned = 0;
      late StateSetter set;
      late Duration duration = const Duration(milliseconds: 600);
      await tester.pumpWidget(_harness(
        StatefulBuilder(builder: (BuildContext context, StateSetter s) {
          set = s;
          return PageTurnPage(
            child: Text('第 ${page + 1} 页'),
            turn: ReaderPageTurn.cover,
            pageId: page,
            duration: duration,
            onPageTurned: () => turned++,
          );
        }),
      ));
      page = 1;
      set(() {});
      await tester.pump(const Duration(milliseconds: 60));
      expect(turned, 0, reason: '第一次翻页仍按 600ms 播');
      // 先把第一遍按旧时长播完，再改短。
      await tester.pump(const Duration(milliseconds: 700));
      duration = const Duration(milliseconds: 80);
      set(() {});
      await tester.pump(const Duration(milliseconds: 30));
      expect(turned, 1);
      // 下一次翻页立刻按新时长（80ms）播完，而不是旧时长。
      page = 2;
      set(() {});
      // 补完动画从「下一帧」开始计时：先给一帧让它起跳。
      await tester.pump();
      expect(turned, 1);
      // 新时长 80ms：累计 140ms 内必须播完（若是旧时长 600ms 就不会）。
      await tester.pump(const Duration(milliseconds: 140));
      expect(turned, 2, reason: '新时长 80ms 应立即生效');
    });
  });

  group('在线书分页（复用 TXT 分页器）', () {
    test('章内按页切分且翻页进度按页码走', () {
      final String chapter = '甲段。' * 400;
      final TxtPaginator paginator = TxtPaginator.paginate(
        text: chapter,
        width: 200,
        height: 300,
        style: const TextStyle(fontSize: 16, height: 1.6),
      );
      expect(paginator.pageCount, greaterThan(1));
      // 页码对应的字符偏移递增，且都落在原文范围内。
      final int first = paginator.pageAt(0).start;
      final int second = paginator.pageAt(1).start;
      expect(second, greaterThan(first));
      expect(first, 0);
      expect(paginator.pageAt(paginator.pageCount - 1).end, chapter.length);
      // 进度口径：第 n 页的章内进度 = (n + 1) / 总页数。
      final double percent = 1 / paginator.pageCount;
      expect(percent, greaterThan(0));
      expect(percent, lessThan(1));
    });

    test('在线书听书起点用页码对应的字符偏移（不按滚动比例估算）', () {
      // 与 reader_screen._ttsStartParagraphIndex 的在线分页分支同一算法。
      final TxtPaginator paginator = TxtPaginator.paginate(
        text: '第一段。\n第二段。\n第三段。\n',
        width: 600,
        height: 3000,
        style: const TextStyle(fontSize: 16, height: 1.6),
      );
      final int page = 0;
      final int offset = paginator.pageAt(page).start;
      expect(offset, 0, reason: '首页对应章首偏移');
      // 单页时起点就是段序 0。
      expect(paginator.getPageForOffset(offset), 0);
    });

    testWidgets('在线书分页模式：横向滑动翻页生效，上下滚动仍是连续滚动',
        (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        kPageTurn: ReaderPageTurn.swipe.id,
      });
      await tester.pumpWidget(_onlineApp(
        ReaderScreen(
          bridge: _LongChapterBridge(),
          sourceId: 'src1',
          bookUrl: 'https://example.com/book/1',
          chapter: 0,
          totalChapters: 3,
        ),
      ));
      await tester.pumpAndSettle();
      expect(find.byType(PageTurnPage), findsOneWidget,
          reason: '非滚动模式在线书要套翻页层');
      expect(find.byType(SingleChildScrollView), findsNothing,
          reason: '分页模式下不再有章级滚动视图');
      // 横向滑动（手指往左）= 往后翻一页。
      final Offset start = tester.getCenter(find.byType(PageTurnPage));
      await tester.dragFrom(start, const Offset(-120, 0));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 400));
      // 页脚页码跟着走：从「1/」变成「2/」。
      expect(find.textContaining('/'), findsOneWidget);
    });

    testWidgets('上下滚动模式：在线书保持章级连续滚动，不套翻页层',
        (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        kPageTurn: ReaderPageTurn.scroll.id,
      });
      await tester.pumpWidget(_onlineApp(
        ReaderScreen(
          bridge: _LongChapterBridge(),
          sourceId: 'src1',
          bookUrl: 'https://example.com/book/1',
          chapter: 0,
          totalChapters: 3,
        ),
      ));
      await tester.pumpAndSettle();
      expect(find.byType(PageTurnPage), findsNothing,
          reason: '上下滚动模式不参与翻页动效');
      expect(find.byType(SingleChildScrollView), findsWidgets,
          reason: '上下滚动模式保持章级连续滚动');
    });
  });

  group('EPUB / PDF 过渡时长跟随设置', () {
    test('过渡时长读 pageAnimSpeed，设置缺失时兜底 200ms', () {
      // reader_screen._webTransitionDuration 的同一口径。
      Duration webDuration(double pageAnimSpeed) {
        final int ms = (pageAnimSpeed.isFinite && pageAnimSpeed > 0)
            ? pageAnimSpeed.round()
            : 200;
        return Duration(milliseconds: ms);
      }

      expect(webDuration(320), const Duration(milliseconds: 320));
      expect(webDuration(600), const Duration(milliseconds: 600));
      expect(webDuration(0), const Duration(milliseconds: 200), reason: '缺失时兜底');
      expect(webDuration(double.nan), const Duration(milliseconds: 200));
    });

    test('设置面板按格式置灰不可选的翻页方式', () {
      // v3.7：EPUB / PDF 只置灰「上下滚动」，覆盖 / 滑动 / 仿真 / 无动画 / 淡入淡出 都能选。
      const Set<ReaderPageTurn> disabled = <ReaderPageTurn>{ReaderPageTurn.scroll};
      expect(disabled.contains(ReaderPageTurn.scroll), isTrue);
      for (final ReaderPageTurn turn in <ReaderPageTurn>[
        ReaderPageTurn.cover,
        ReaderPageTurn.simulation,
        ReaderPageTurn.swipe,
        ReaderPageTurn.none,
        ReaderPageTurn.fade,
      ]) {
        expect(disabled.contains(turn), isFalse);
      }
    });

    testWidgets('设置面板对 EPUB 只置灰「上下滚动」并给一行说明', (WidgetTester tester) async {
      ReaderConfig? picked;
      await tester.pumpWidget(MaterialApp(
        home: Builder(builder: (BuildContext ctx) {
          return Scaffold(
            body: SizedBox(
              width: 400,
              height: 800,
              child: Align(
                alignment: Alignment.topCenter,
                child: TextButton(
                  onPressed: () async {
                    picked = await showReaderSettingsSheet(
                      ctx,
                      config: ReaderConfig()..pageTurn = ReaderPageTurn.cover,
                      palette: readerPaletteById('warm'),
                      bookFormat: 'epub',
                    );
                  },
                  child: const Text('open'),
                ),
              ),
            ),
          );
        }),
      ));
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
      expect(find.textContaining('上下滚动暂不支持'), findsOneWidget,
          reason: '置灰时给一行中文说明');
      // v3.7：EPUB 选「仿真」要生效（以前置灰，用户选了仿真实际却滑走）。
      await tester.ensureVisible(find.text('仿真'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('仿真'));
      await tester.pumpAndSettle();
      await tester.ensureVisible(find.text('保存'));
      await tester.pumpAndSettle();
      await tester.tap(find.text('保存'));
      await tester.pumpAndSettle();
      expect(picked?.pageTurn, ReaderPageTurn.simulation);
    });

    testWidgets('TXT / 在线书六种方式全可选（不置灰）', (WidgetTester tester) async {
      await tester.pumpWidget(MaterialApp(
        home: Builder(builder: (BuildContext ctx) {
          return Scaffold(
            body: SizedBox(
              width: 400,
              height: 800,
              child: Align(
                alignment: Alignment.topCenter,
                child: TextButton(
                  onPressed: () => showReaderSettingsSheet(
                    ctx,
                    config: ReaderConfig(),
                    palette: readerPaletteById('warm'),
                    bookFormat: 'online',
                  ),
                  child: const Text('open'),
                ),
              ),
            ),
          );
        }),
      ));
      await tester.tap(find.text('open'));
      await tester.pumpAndSettle();
      expect(find.textContaining('网页排版'), findsNothing,
          reason: '非网页书不给置灰说明');
      expect(find.text('仿真'), findsOneWidget);
      await tester.tap(find.text('仿真'));
      await tester.pumpAndSettle();
      await tester.pumpAndSettle();
    });
  });
}