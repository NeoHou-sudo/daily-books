import 'dart:async';

import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 探针：数刷新过程中界面上同时有几个「转圈」。
///
/// `RefreshProgressIndicator` 是 `CircularProgressIndicator` 的子类，
/// `find.byType(CircularProgressIndicator)` 会把下拉自带的圈也数进来，
/// 所以这里分成两个口径：
/// - `refresh=` 下拉手势自带的圈（`RefreshProgressIndicator`）
/// - `own=` 界面自己画的圈（`_buildBodyInner` 的中心圈 + 栏底「加载中…」的圈）
class _FakeBridge extends NativeBridge {
  _FakeBridge() {
    available = true;
  }

  bool hold = false;
  bool failColumn = false;
  bool emptyBooks = false;
  Completer<void>? _hold;

  void release() {
    hold = false;
    final Completer<void>? pending = _hold;
    _hold = null;
    pending?.complete();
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
            <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': '按你的书库口味'},
            <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': '按书库种子算的新书'},
          ],
          'column': 'today',
          'books': emptyBooks
              ? <Object?>[]
              : <Object?>[
                  for (int i = 0; i < 12; i++)
                    <String, dynamic>{'title': '书$i', 'author': '作者', 'why': '理由'},
                ],
          'cursor': 'today:1',
          'has_more': true,
        };
      case 'feed.column':
        if (failColumn) {
          return <String, dynamic>{'ok': false, 'error': '这一栏取书失败，稍后重试'};
        }
        return <String, dynamic>{
          'ok': true,
          'column': '${params['column']}',
          'books': <Object?>[
            for (int i = 0; i < 12; i++)
              <String, dynamic>{'title': '栏${params['column']}$i', 'author': '作者', 'why': '理由'},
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

void main() {
  testWidgets('A: 有卡片时下拉刷新', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(bridge: bridge))));
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);

    bridge.hold = true;
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 320), 900);
    await tester.pump(const Duration(milliseconds: 30));
    await tester.pump(const Duration(milliseconds: 30));
    print('A_cards_pull_refresh refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length} '
        'loading_footer=${find.textContaining('加载中').evaluate().length} '
        'cards_visible=${find.text('书0').evaluate().length}');
    bridge.release();
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);
  });

  testWidgets('A2: 有卡片时下拉，卡片清掉瞬间', (WidgetTester tester) async {
    // 和 A 同一条路，但把卡片数清成 1（短列表），
    // 看「_clearColumns 之后、新数据回来之前」的那一帧到底有没有中心圈。
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(key: key, bridge: bridge))));
    await tester.pumpAndSettle();

    bridge.hold = true;
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 320), 900);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 20));
    await tester.pump(const Duration(milliseconds: 20));
    print('A2_cards_pull_cleared refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length} '
        'cards_visible=${find.text('书0').evaluate().length} '
        'tabs=${find.byKey(const ValueKey<String>('feed-column-tab-today'))
            .evaluate()
            .isNotEmpty}');
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('C: 一栏加载失败后下拉', (WidgetTester tester) async {
    // feed.column 报错 → column.error 非空 → _hasNoCards 判定为「有内容」，
    // 中心圈不出现，只剩下拉自带的圈。这里看它到底显示什么。
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(key: key, bridge: bridge))));
    await tester.pumpAndSettle();

    bridge.hold = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    print('C_shuffle_after_clear refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length} '
        'empty_text=${find.textContaining('还没有推荐内容').evaluate().length} '
        'no_cards=${find.byKey(const Key('feed-legacy')).evaluate().length}');
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('E2: 引擎回空书单时下拉刷新', (WidgetTester tester) async {
    // feed.start 回空 books → 卡片真的被清掉、_hasNoCards 为真。
    // 这时下拉：下拉圈 + 中心圈会不会同时出现？
    final _FakeBridge bridge = _FakeBridge();
    bridge.emptyBooks = true;
    await tester.binding.setSurfaceSize(const Size(390, 844));
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(key: key, bridge: bridge))));
    await tester.pumpAndSettle();
    print('E2_empty_start_before refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length}');

    bridge.hold = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    print('E2_empty_start_shuffling refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length}');
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('F: 下拉过程中卡片被清掉的那一帧', (WidgetTester tester) async {
    // 目的：抓到「_clearColumns 之后、新数据回来之前」那一帧。
    // 做法：hold 住 feed.start，让它慢一点；卡片在 _resetAndStart 里先被清掉。
    // 结果（frame 表）：refresh=true own=1 cards=0 —— 两个圈同时在屏上。
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(bridge: bridge))));
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);

    bridge.hold = true;
    await tester.drag(find.byType(CustomScrollView), const Offset(0, 600),
        touchSlopY: 10);
    String? hit;
    for (int i = 0; i < 40; i++) {
      await tester.pump(const Duration(milliseconds: 16));
      final bool refresh = _refreshSpinnerInTree(tester);
      final int own = _ownSpinners(tester);
      final int cards = find.text('书0').evaluate().length;
      if (refresh && own > 0) {
        hit = 'frame$i refresh=$refresh own=$own cards=$cards';
        break;
      }
    }
    // 这一帧里两个圈同时在：下拉圈 + 中心圈。
    print('F_sweep hit=$hit');
    expect(hit, isNull,
        reason: '下拉刷新过程中同时出现了两个转圈（下拉圈 + 中心圈）：$hit');
    bridge.release();
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);
  });

  testWidgets('E3: 栏报错后真·下拉', (WidgetTester tester) async {
    // 两栏：today 由 feed.start 带回，zrec 走 feed.column 报错。
    // column.error 非空 → `_hasNoCards` 判为「有内容」→ 中心圈不会出现。
    // 这时真·下拉手势，看是否只剩一个下拉圈。
    final _FakeBridge bridge = _FakeBridge();
    bridge.failColumn = true;
    await tester.binding.setSurfaceSize(const Size(390, 844));
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(bridge: bridge))));
    await tester.pumpAndSettle();
    final int errBefore =
        find.textContaining('这一栏取书失败').evaluate().length;

    bridge.hold = true;
    await tester.fling(find.byType(CustomScrollView), const Offset(0, 320), 900);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 20));
    print('E3_pull_col_error col_err=$errBefore '
        'refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length}');
    bridge.release();
    await tester.pumpAndSettle();
  });

  testWidgets('D: 空列表首次加载（从没同步过）', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(bridge: bridge))));
    await tester.pumpAndSettle();
    print('D_first_load refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length} '
        'cards=${find.text('书0').evaluate().length}');
  });

  testWidgets('B: 右上角换一批（无下拉手势）', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.binding.setSurfaceSize(const Size(390, 844));
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(
        MaterialApp(home: Scaffold(body: FeedScreen(key: key, bridge: bridge))));
    await tester.pumpAndSettle();

    bridge.hold = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    print('B_shuffle_button refresh=${_refreshSpinnerInTree(tester)} '
        'own=${_ownSpinners(tester)} '
        'loading_center=${find.textContaining('正在加载').evaluate().length} '
        'cards_visible=${find.text('书0').evaluate().length}');
    bridge.release();
    await tester.pumpAndSettle();
    expect(find.text('书0'), findsOneWidget);
  });
}
