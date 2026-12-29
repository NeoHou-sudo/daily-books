import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.11 AC4：下拉刷新 / 换一批同时刷新 Z-Library 额度。
///
/// - 下拉刷新（换一批）会调 `zlib.quota`，刷新结束时额度条显示新数字；
/// - 栏头「刷新本栏」也会调 `zlib.quota`；
/// - 额度刷新失败时保留旧数字。

void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

class _QuotaBridge extends NativeBridge {
  _QuotaBridge({
    this.freshQuota,
    this.freshSequence = const <Map<String, dynamic>>[],
  }) {
    available = true;
  }

  /// `zlib.status` 返回的额度（本地缓存）；测试都用默认值。
  final Map<String, dynamic> quota =
      const <String, dynamic>{'used': 6, 'limit': 10, 'remaining': 4};

  /// `zlib.quota`（联网刷新）返回的新额度；null 表示刷新失败。
  final Map<String, dynamic>? freshQuota;

  /// `zlib.quota` 按调用顺序返回的额度（用于验证「刷新后额度条更新」）。
  final List<Map<String, dynamic>> freshSequence;

  final List<String> calls = <String>[];
  int quotaCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'zlib.status':
        return <String, dynamic>{
          'ok': true,
          'configured': quota.isNotEmpty,
          'quota': quota,
        };
      case 'zlib.quota':
        quotaCalls++;
        if (freshSequence.isNotEmpty) {
          final int idx =
              quotaCalls - 1 < freshSequence.length ? quotaCalls - 1 : freshSequence.length - 1;
          return <String, dynamic>{'ok': true, ...freshSequence[idx]};
        }
        final Map<String, dynamic>? fresh = freshQuota;
        if (fresh == null) {
          return <String, dynamic>{'ok': false, 'error': '没网'};
        }
        return <String, dynamic>{'ok': true, ...fresh};
      case 'zlib.sync_status':
        // 已同步过、不算过期：不触发自动同步。
        return <String, dynamic>{
          'ok': true,
          'syncing': false,
          'step': '',
          'percent': 0,
          'last_at': 100,
          'age_secs': 10,
          'attempt_age_secs': 10,
          'counts': <String, dynamic>{},
          'failed': <String>[],
          'truncated': false,
          'sync_done': false,
          'quota': quota,
        };
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'today',
          'columns': <Object?>[
            <String, dynamic>{
              'id': 'zrec',
              'title': 'Z-Library 推荐',
              'subtitle': '按书库种子算的新书',
            },
          ],
          'column': 'zrec',
          'books': <Object?>[
            <String, dynamic>{'title': '书A', 'author': '作者', 'why': '理由'},
          ],
          'has_more': false,
        };
      case 'feed.column':
        return <String, dynamic>{
          'ok': true,
          'column': '${params['column'] ?? ''}',
          'books': <Object?>[
            <String, dynamic>{'title': '栏目书', 'author': '作者', 'why': '理由'},
          ],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('下拉刷新（换一批）会调 zlib.quota，刷新结束时额度条为新数字',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    // 首次联网刷新返回 remaining:3；下拉刷新后再返回 remaining:1。
    final _QuotaBridge bridge = _QuotaBridge(
      freshSequence: <Map<String, dynamic>>[
        <String, dynamic>{'used': 7, 'limit': 10, 'remaining': 3},
        <String, dynamic>{'used': 9, 'limit': 10, 'remaining': 1},
      ],
    );
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(MaterialApp(home: FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('还剩 3 本'), findsOneWidget);
    final int before = bridge.quotaCalls;

    // 换一批（与下拉刷新走同一条 `_resetAndStart`）。
    await key.currentState!.shuffleBatch();
    await tester.pumpAndSettle();

    expect(bridge.quotaCalls, greaterThan(before));
    // 刷新结束时额度条已是新数字（3 → 1）。
    expect(find.text('还剩 1 本'), findsOneWidget);
    expect(find.text('还剩 3 本'), findsNothing);
  });

  testWidgets('栏头「刷新本栏」也会调 zlib.quota', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _QuotaBridge bridge = _QuotaBridge(
      freshQuota: <String, dynamic>{'used': 8, 'limit': 10, 'remaining': 2},
    );
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    final int before = bridge.quotaCalls;

    // 额度浮条叠在栏头刷新按钮上，`tap` 会误触浮条；这里直接调用按钮的 onPressed，
    // 验证「刷新本栏」确实触发额度联网刷新。
    final Finder refresh =
        find.byKey(const ValueKey<String>('feed-column-refresh-zrec'));
    final IconButton button = tester.widget<IconButton>(refresh);
    expect(button.onPressed, isNotNull);
    button.onPressed!();
    await tester.pump();
    await tester.pump();

    expect(bridge.quotaCalls, greaterThan(before));
  });

  testWidgets('额度刷新失败时保留旧数字，不弹错', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    // freshQuota 为空 → `zlib.quota` 返回失败。
    final _QuotaBridge bridge = _QuotaBridge();
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(MaterialApp(home: FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('还剩 4 本'), findsOneWidget);

    await key.currentState!.shuffleBatch();
    await tester.pumpAndSettle();

    // 失败保留旧值。
    expect(find.text('还剩 4 本'), findsOneWidget);
    expect(find.textContaining('错误'), findsNothing);
  });
}
