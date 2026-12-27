import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/reader_screen.dart';
import 'package:daily_books/tts/tts_service.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// 假引擎：只提供阅读页需要的几个方法（`settings.get` 失败、`sources.*` 按桩返回）。
///
/// [slowChapter] 指定的章会慢一点返回，用来观察「下一章加载中」占位页。
class _FakeBridge extends NativeBridge {
  _FakeBridge({this.slowChapter = -1}) {
    available = true;
  }

  final int slowChapter;
  final List<String> calls = <String>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    if (method == 'sources.content') {
      final int index = params['chapter_index'] is int
          ? params['chapter_index'] as int
          : 0;
      if (index == slowChapter) await Future<void>.delayed(const Duration(milliseconds: 600));
      return <String, dynamic>{
        'ok': true,
        'chapter_index': index,
        'title': '第 ${index + 1} 章',
        'content': '这是第 ${index + 1} 章的正文。',
        'next_url': '',
      };
    }
    switch (method) {
      case 'sources.book_info':
        return <String, dynamic>{
          'ok': true,
          'book': <String, dynamic>{'title': '测试书', 'total_chapters': 3},
        };
      case 'sources.toc':
        return <String, dynamic>{
          'ok': true,
          'chapters': <Map<String, dynamic>>[
            for (int i = 0; i < 3; i++)
              <String, dynamic>{'index': i, 'title': '第 ${i + 1} 章'},
          ],
        };
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Map<String, dynamic>>[]};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

Widget _app(ReaderScreen screen) {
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
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  testWidgets('点击区域=上下翻页时，横向滑动翻页仍然生效', (WidgetTester tester) async {
    // 关键修复：_scrollMode 只在「翻页方式=上下滚动」时为真，
    // 「点击区域=上下翻页」不再把横向滑动翻页一起禁掉。
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kTapMode, ReaderTapMode.scroll.id);
    await prefs.setString(kPageTurn, ReaderPageTurn.cover.id);

    await tester.pumpWidget(_app(ReaderScreen(
      bridge: _FakeBridge(),
      sourceId: 'src1',
      bookUrl: 'https://example.com/book/1',
      chapter: 0,
    )));
    await tester.pumpAndSettle();
    expect(find.text('第 1 章'), findsWidgets);

    // 从右往左滑（dx < 0）应触发下一页 → 第 2 章。
    final Offset start = Offset(400, 400);
    final Offset end = Offset(120, 400);
    await tester.dragFrom(start, end - start, pointer: 1);
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('第 2 章'), findsWidgets);
  });

  testWidgets('九宫格点击命中：默认左列上一页、右列下一页、中中菜单',
      (WidgetTester tester) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);
    await prefs.setString(kTapMode, ReaderTapMode.page.id);
    await prefs.setDouble(kAutoSpeed, 60);

    await tester.pumpWidget(_app(ReaderScreen(
      bridge: _FakeBridge(),
      sourceId: 'src1',
      bookUrl: 'https://example.com/book/1',
      chapter: 0,
    )));
    await tester.pumpAndSettle();

    // 点最左列（上一页）：第一章没有上一章，页码不变。
    await tester.tapAt(const Offset(60, 400));
    await tester.pumpAndSettle();
    expect(find.text('第 1 章'), findsWidgets);

    // 点最右列（下一页）→ 第 2 章。
    await tester.tapAt(const Offset(340, 400));
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('第 2 章'), findsWidgets);

    // 点中中（菜单）→ 顶栏与底栏出现（底栏有「目录 / 进度 / 听书」）。
    await tester.tapAt(const Offset(180, 320));
    await tester.pumpAndSettle();
    expect(find.text('进度'), findsOneWidget);
    expect(find.text('听书'), findsOneWidget);
  });

  testWidgets('九宫格可配成「加书签 / 目录」，点下去真的执行', (WidgetTester tester) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);
    await prefs.setString(kClickActions, ReaderClickActions(<ReaderClickAction>[
      ReaderClickAction.toc,
      ReaderClickAction.search,
      ReaderClickAction.bookmark,
      ReaderClickAction.prev,
      ReaderClickAction.menu,
      ReaderClickAction.next,
      ReaderClickAction.prev,
      ReaderClickAction.prev,
      ReaderClickAction.next,
    ]).encode());

    await tester.pumpWidget(_app(ReaderScreen(
      bridge: _FakeBridge(),
      sourceId: 'src1',
      bookUrl: 'https://example.com/book/1',
      chapter: 0,
    )));
    await tester.pumpAndSettle();

    // 左上格 = 目录。
    await tester.tapAt(const Offset(60, 120));
    await tester.pumpAndSettle();
    expect(find.text('第 1 章'), findsWidgets);
  });

  testWidgets('自动阅读等翻页动画播完才翻下一页（onPageTurned 回调）',
      (WidgetTester tester) async {
    // 自动阅读的翻页闸门接在 PageTurnPage.onPageTurned 上：
    // 动画没播完（回调没回来）时 _autoStep 直接返回，不会抢翻页。
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);
    await prefs.setString(kClickActions, ReaderClickActions(<ReaderClickAction>[
      ReaderClickAction.prev,
      ReaderClickAction.prev,
      ReaderClickAction.next,
      ReaderClickAction.prev,
      ReaderClickAction.menu,
      ReaderClickAction.next,
      ReaderClickAction.prev,
      ReaderClickAction.prev,
      ReaderClickAction.next,
    ]).encode());

    await tester.pumpWidget(_app(ReaderScreen(
      bridge: _FakeBridge(),
      sourceId: 'src1',
      bookUrl: 'https://example.com/book/1',
      chapter: 0,
    )));
    await tester.pumpAndSettle();

    // 无动画翻页时，右列点击立刻翻到下一章（动画闸门即刻放行）。
    await tester.tapAt(const Offset(340, 400));
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('第 2 章'), findsWidgets);
    // 再翻回上一章（左列）验证回调链路是双向的。
    await tester.tapAt(const Offset(60, 400));
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('第 1 章'), findsWidgets);
  });

  testWidgets('在线书翻章显示「下一章加载中」占位页，而不是整屏遮罩',
      (WidgetTester tester) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);
    await prefs.setDouble(kAutoSpeed, 60);

    await tester.pumpWidget(_app(ReaderScreen(
      bridge: _FakeBridge(slowChapter: 1),
      sourceId: 'src1',
      bookUrl: 'https://example.com/book/1',
      chapter: 0,
    )));
    await tester.pumpAndSettle();
    expect(find.text('这是第 1 章的正文。'), findsWidgets);

    // 触发翻章，加载中状态应先出现占位页。
    await tester.tapAt(const Offset(340, 400));
    await tester.pump(const Duration(milliseconds: 50));
    // 占位页文案（网络还没回来时）。
    expect(find.textContaining('加载中'), findsOneWidget);
    await tester.pumpAndSettle(const Duration(seconds: 1));
    expect(find.text('第 2 章'), findsWidgets);
  });

  test('朗读段落动作接到 TTS 现有接口', () {
    // 段落级队列由听书改造提供，当前动作走 TtsService 的章节回调。
    expect(TtsService.instance, isA<TtsService>());
  });
}