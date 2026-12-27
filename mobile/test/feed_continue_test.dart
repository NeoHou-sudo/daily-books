import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';

/// 假引擎：记录调用、按方法名回固定数据。
class _FakeBridge extends NativeBridge {
  _FakeBridge(this.nextBatches) {
    available = true;
  }

  /// 每次 `feed.next` 依次弹出的一批（书名）。
  final List<List<String>> nextBatches;
  int _nextIndex = 0;

  final List<String> calls = <String>[];
  final List<Map<String, dynamic>> nextParams = <Map<String, dynamic>>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    switch (method) {
      case 'catalog.stats':
        return <String, dynamic>{'ok': true, 'total': 100};
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'books': <Object?>[
            for (int i = 0; i < 12; i++)
              <String, dynamic>{'title': '首批书$i', 'author': '作者', 'why': '理由'},
          ],
          'has_more': true,
        };
      case 'feed.next':
        nextParams.add(Map<String, dynamic>.from(params));
        final List<String> batch = _nextIndex < nextBatches.length
            ? nextBatches[_nextIndex++]
            : <String>[];
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'books': <Object?>[
            for (final String title in batch)
              <String, dynamic>{'title': title, 'author': '作者', 'why': '理由'},
          ],
          'has_more': _nextIndex < nextBatches.length,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  testWidgets('推荐页没有任何加载按钮，滑到底自动继续加载', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(<List<String>>[
      <String>['第二批甲', '第二批乙'],
      <String>[],
    ]);
    await tester.pumpWidget(MaterialApp(
      home: FeedScreen(bridge: bridge),
    ));
    await tester.pumpAndSettle();

    // 首批卡片在，没有任何「换一批 / 继续加载」按钮。
    expect(find.text('首批书0'), findsOneWidget);
    expect(find.text('换一批'), findsNothing);
    expect(find.text('继续加载'), findsNothing);
    expect(find.byType(TextButton), findsNothing);
    expect(bridge.calls, contains('feed.start'));

    // 滑到底 → 自动调 feed.next，并带上会话 id。
    await tester.drag(find.byType(CustomScrollView), const Offset(0, -4000));
    await tester.pumpAndSettle();
    expect(bridge.calls.where((String m) => m == 'feed.next').length, 1);
    expect(bridge.nextParams.single['session_id'], 's1');

    // 继续滑到底 → 再来一批，空了就显示到底提示（仍然没有按钮）。
    await tester.drag(find.byType(CustomScrollView), const Offset(0, -4000));
    await tester.pumpAndSettle();
    expect(bridge.calls.where((String m) => m == 'feed.next').length, 2);
    expect(find.text('已经到底了，下拉可重新开始'), findsOneWidget);
    expect(find.byType(TextButton), findsNothing);
    expect(find.text('换一批'), findsNothing);
  });

  testWidgets('下拉刷新会先清会话再重新开始', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(<List<String>>[]);
    await tester.pumpWidget(MaterialApp(
      home: FeedScreen(bridge: bridge),
    ));
    await tester.pumpAndSettle();

    // 下拉刷新：从顶部往下拖。
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 400), 1000);
    // 「正在换一批…」的转圈会一直转，pumpAndSettle 等不到静止，按帧推。
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(milliseconds: 200));

    final int reset = bridge.calls.where((String m) => m == 'feed.reset').length;
    final int start = bridge.calls.where((String m) => m == 'feed.start').length;
    expect(reset, greaterThanOrEqualTo(2));
    expect(start, greaterThanOrEqualTo(2));
  });
}
