import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：记录 `feed.start` / `feed.next` 的入参，按批回固定书名。
class _FakeBridge extends NativeBridge {
  _FakeBridge({this.firstBatch = 24, this.nextBatches}) {
    available = true;
  }

  final int firstBatch;
  final List<List<String>>? nextBatches;
  int _nextIndex = 0;

  /// 让第二次起的 `feed.start` 慢一点，好在测试里看到「正在换一批…」。
  Duration startDelay = Duration.zero;

  final List<Map<String, dynamic>> startParams = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> nextParams = <Map<String, dynamic>>[];
  int resetCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'zlib.status':
        return <String, dynamic>{'ok': true, 'configured': false, 'quota': null};
      case 'zlib.sync_status':
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
      case 'feed.reset':
        resetCalls++;
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        startParams.add(Map<String, dynamic>.from(params));
        if (startParams.length > 1 && startDelay > Duration.zero) {
          await Future<void>.delayed(startDelay);
        }
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'online',
          'books': <Object?>[
            for (int i = 0; i < firstBatch; i++)
              <String, dynamic>{'title': '首批书$i', 'author': '作者'},
          ],
          'has_more': true,
        };
      case 'feed.next':
        nextParams.add(Map<String, dynamic>.from(params));
        final List<List<String>> batches = nextBatches ?? const <List<String>>[];
        final List<String> batch = _nextIndex < batches.length
            ? batches[_nextIndex++]
            : <String>[];
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'today',
          'books': <Object?>[
            for (final String title in batch)
              <String, dynamic>{'title': title, 'author': '作者'},
          ],
          'has_more': _nextIndex < batches.length,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  testWidgets('下拉换一批：feed.start 带 shuffle:true，并先 feed.reset',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(bridge.startParams.length, 1);
    expect(bridge.startParams.single.containsKey('shuffle'), isFalse);

    bridge.startDelay = const Duration(seconds: 2);
    // 从列表顶部往下拖 = 下拉刷新。
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 400), 1000);
    for (int i = 0; i < 4; i++) {
      await tester.pump(const Duration(milliseconds: 100));
    }

    expect(bridge.startParams.length, 2);
    final Map<String, dynamic> second = bridge.startParams.last;
    expect(second['shuffle'], isTrue, reason: '换一批必须带 shuffle');
    expect(second['count'], 24);
    expect(bridge.resetCalls, greaterThanOrEqualTo(2));
    // v3.8 AC1：刷新期间不再显示「正在换一批…」文字（以前会叠出多个转圈），
    // 下拉手势自带的转圈就是唯一提示。
    expect(find.text('正在换一批…'), findsNothing);
    expect(find.byType(RefreshProgressIndicator), findsOneWidget);

    // 换一批做完后转圈必须自己收起来。
    await tester.pump(const Duration(seconds: 3));
    await tester.pumpAndSettle();
    expect(find.byType(RefreshProgressIndicator), findsNothing);
  });

  testWidgets('预载阈值：距底 1.5 屏内就自动加载下一批', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      firstBatch: 24,
      nextBatches: <List<String>>[<String>['第二批甲', '第二批乙'], <String>[]],
    );
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('首批书0'), findsOneWidget);
    expect(bridge.nextParams.isEmpty, isTrue);

    // 一直往上滑到底：滑到底部时剩余距离 < 1.5 屏，触发下一批预载。
    for (int i = 0; i < 20; i++) {
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -400));
      await tester.pump(const Duration(milliseconds: 60));
    }
    await tester.pump(const Duration(milliseconds: 200));
    expect(bridge.nextParams.length, greaterThanOrEqualTo(1),
        reason: '滑到接近底部必须自动拉下一批');
    expect(bridge.nextParams.first['session_id'], 's1');
    expect(bridge.nextParams.first['count'], 24);
  });

  testWidgets('换一批会清空卡片与去重集合（不再出现上一批的书）',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(firstBatch: 24);
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('首批书23'), findsOneWidget);

    await tester.fling(find.byType(CustomScrollView), const Offset(0, 400), 1000);
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(milliseconds: 200));

    // 新会话重新装载，卡片从新的 firstBatch 开始（同引擎下首批书名相同，
    // 关键判据是 reset 调过 + shuffle 带上，且没有旧批残留导致的重复）。
    expect(bridge.resetCalls, greaterThanOrEqualTo(2));
    expect(find.text('首批书0'), findsOneWidget);
  });

  testWidgets('换一批与预载不会串号：后到的批次才生效', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      firstBatch: 24,
      nextBatches: <List<String>>[<String>['第二批甲'], <String>[]],
    );
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    for (int i = 0; i < 20; i++) {
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -400));
      await tester.pump(const Duration(milliseconds: 80));
    }
    await tester.pump(const Duration(milliseconds: 120));
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 400), 1000);
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(milliseconds: 200));

    // 两路请求都完成后界面只能有一套卡片，且没有重复书名。
    final Iterable<Element> elements = find.textContaining('第二批').evaluate();
    final List<String> titles = <String>[];
    for (final Element e in elements) {
      final Text w = e.widget as Text;
      titles.add(w.data ?? '');
    }
    expect(titles.toSet().length, titles.length,
        reason: '同一本书不能出现两次');
  });
}