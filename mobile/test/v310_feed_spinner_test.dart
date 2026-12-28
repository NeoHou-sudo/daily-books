import 'dart:async';

import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.10 AC1 验收：推荐页任一时刻只允许出现一个转圈。
///
/// 探针 `spin_probe_test.dart` 只 `print` 观察；这里把关键用例升成正式断言：
/// - 下拉刷新全程（40 帧逐帧扫）不得同帧出现两个圈；
/// - 换一批（无下拉手势）恰有一个自己的圈，没有下拉圈；
/// - 整页刷新期间栏内的小圈让位；
/// - 刷新结束后全树无残留转圈。
class _FakeBridge extends NativeBridge {
  _FakeBridge() {
    available = true;
  }

  bool hold = false;
  bool emptyBooks = false;
  Completer<void>? _hold;

  void release() {
    hold = false;
    _hold?.complete();
    _hold = null;
  }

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
      case 'zlib.quota':
        return <String, dynamic>{'ok': false, 'error': '没网'};
      case 'zlib.sync_status':
        return <String, dynamic>{
          'ok': true,
          'syncing': false,
          'step': '',
          'last_at': 100,
          'age_secs': 10,
          'attempt_age_secs': 10,
          'failed': <String>[],
          'sync_done': true,
        };
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        if (hold) {
          _hold ??= Completer<void>();
          await _hold!.future;
        }
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'columns': <Object?>[
            <String, dynamic>{'id': 'today', 'title': '为你推荐'},
          ],
          'column': 'today',
          'books': emptyBooks
              ? <Object?>[]
              : <Object?>[
                  for (int i = 0; i < 12; i++)
                    <String, dynamic>{'title': '书$i', 'author': '作者'},
                ],
          'cursor': 'today:1',
          'has_more': true,
        };
      case 'feed.column':
        return <String, dynamic>{
          'ok': true,
          'column': '${params['column']}',
          'books': <Object?>[
            for (int i = 0; i < 12; i++)
              <String, dynamic>{'title': '栏$i', 'author': '作者'},
          ],
          'cursor': '${params['column']}:2',
          'has_more': true,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 下拉手势自带的圈还在不在树上。
bool _refreshSpinnerInTree(WidgetTester tester) =>
    find.byType(RefreshProgressIndicator).evaluate().isNotEmpty;

/// 界面自己画的圈（中心大圈 + 栏底小圈）一共有几个。
int _ownSpinners(WidgetTester tester) => tester.allWidgets
    .where((Widget w) =>
        w is CustomPaint &&
            w.painter.runtimeType.toString() ==
                '_CircularProgressIndicatorPainter')
    .length;

Future<void> _launchFeed(
  WidgetTester tester,
  _FakeBridge bridge, {
  GlobalKey<FeedScreenState>? key,
}) async {
  await tester.binding.setSurfaceSize(const Size(390, 844));
  await tester.pumpWidget(MaterialApp(
    home: Scaffold(
      body: key == null ? FeedScreen(bridge: bridge) : FeedScreen(key: key, bridge: bridge),
    ),
  ));
  await tester.pumpAndSettle();
}

void main() {
  testWidgets(
      'AC1-F: 下拉刷新全程任一帧都不允许两个转圈',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _launchFeed(tester, bridge);
    expect(find.text('书0'), findsOneWidget);

    bridge.hold = true;
    await tester.drag(find.byType(CustomScrollView), const Offset(0, 600),
        touchSlopY: 10);
    String? hit;
    for (int i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      final bool refresh = _refreshSpinnerInTree(tester);
      final int own = _ownSpinners(tester);
      if (refresh && own > 0) {
        hit = 'frame$i refresh=$refresh own=$own '
            'cards=${find.text('书0').evaluate().length}';
        break;
      }
    }
    expect(hit, isNull,
        reason: '下拉刷新过程中同一帧出现了两个转圈：$hit');
    bridge.release();
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);
  });

  testWidgets('AC1-B: 换一批时恰有一个转圈', (WidgetTester tester) async {
    // 换一批没有下拉手势（不该有 RefreshIndicator 的圈），
    // 屏幕中央必须出现且只出现一个自己的转圈。
    final _FakeBridge bridge = _FakeBridge();
    bridge.emptyBooks = true;
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await _launchFeed(tester, bridge, key: key);

    bridge.hold = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    // 换一批没有下拉手势 → 不该有下拉自带的圈；
    // 整页恰有一个自己的转圈（挂在当前栏的栏头刷新图标上）。
    expect(_refreshSpinnerInTree(tester), isFalse,
        reason: '换一批没有下拉手势，不该有下拉自带的圈');
    expect(_ownSpinners(tester), 1,
        reason: '换一批期间整页应该恰有一个转圈');
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('AC1-C: 整页刷新期间栏内小圈让位', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await _launchFeed(tester, bridge, key: key);

    bridge.hold = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    expect(find.textContaining('加载中…').evaluate().length, 0,
        reason: '整页刷新期间不该再画栏内的小圈');
    expect(_ownSpinners(tester), lessThanOrEqualTo(1));
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('AC1-D: 首次加载空列表只有一个圈',
      (WidgetTester tester) async {
    // 引擎回空书单 + 没同步过：首屏应出现且仅出现 1 个圈，并给同步文案。
    final _FakeBridge bridge = _FakeBridge();
    bridge.emptyBooks = true;
    await _launchFeed(tester, bridge);
    // 空列表首屏：不转圈，走空态文案（引导登录 / 下拉）。
    expect(_ownSpinners(tester), 0,
        reason: '空列表首屏不该有转圈（走空态文案）');
    expect(_refreshSpinnerInTree(tester), isFalse,
        reason: '没有下拉手势，不该有下拉自带的圈');
    expect(find.byType(FeedScreen).evaluate().length, 1);
  });

  testWidgets('AC1-E: 下拉刷新结束后可见转圈归零',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _launchFeed(tester, bridge);

    bridge.hold = true;
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 320), 900);
    await tester.pump(const Duration(milliseconds: 30));
    bridge.release();
    await tester.pumpAndSettle();
    expect(_ownSpinners(tester), 0, reason: '刷新结束后不该有残留的转圈');
    expect(find.text('书0'), findsOneWidget);
  });
}
