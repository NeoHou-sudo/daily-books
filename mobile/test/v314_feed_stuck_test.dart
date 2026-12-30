import 'dart:async';

import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.14 推荐页「一直转圈」回归：
/// - 首屏不再等联网额度（额度很慢/卡住时卡片照常出来）；
/// - 连点推荐 / 多次刷新额度只发一次 `zlib.quota`；
/// - 后台同步永远不结束时，到截止时间停止等待、不递归重开同步；
/// - 首屏异常能结束转圈并显示可重试的错误。

void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

class _StuckBridge extends NativeBridge {
  _StuckBridge({
    this.quotaCompleter,
    this.syncStatus,
    this.syncStart,
    this.throwOnFeedStart = false,
  }) {
    available = true;
  }

  /// 非空时 `zlib.quota` 一直等它完成（模拟慢网络）。
  final Completer<Map<String, dynamic>>? quotaCompleter;

  /// 非空时 `zlib.sync_status` 按调用序号返回列表里的响应（最后一个重复使用）。
  final List<Map<String, dynamic>>? syncStatus;

  /// `zlib.sync` 的响应；默认跳过（不触发同步）。
  final Map<String, dynamic>? syncStart;

  final bool throwOnFeedStart;

  final List<String> calls = <String>[];
  int quotaCalls = 0;
  int syncCalls = 0;
  int syncStatusCalls = 0;
  int feedStartCalls = 0;

  Map<String, dynamic> _status(int idx) {
    final List<Map<String, dynamic>>? list = syncStatus;
    if (list == null || list.isEmpty) {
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
        'sync_done': true,
        'attempt': 0,
        'finished_attempt': 0,
      };
    }
    return list[idx < list.length ? idx : list.length - 1];
  }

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
        return <String, dynamic>{'ok': true, 'configured': true, 'quota': <String, dynamic>{'remaining': 4}};
      case 'zlib.quota':
        quotaCalls++;
        final Completer<Map<String, dynamic>>? c = quotaCompleter;
        if (c != null) return c.future;
        return <String, dynamic>{'ok': true, 'used': 6, 'limit': 10, 'remaining': 4};
      case 'zlib.sync_status':
        return _status(syncStatusCalls++);
      case 'zlib.sync':
        syncCalls++;
        return syncStart ?? <String, dynamic>{'ok': true, 'syncing': false, 'skipped': true};
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        feedStartCalls++;
        if (throwOnFeedStart) throw StateError('引擎炸了');
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'today',
          'columns': <Object?>[
            <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': ''},
          ],
          'column': 'zrec',
          'books': <Object?>[
            <String, dynamic>{'title': '卡住了吗书', 'author': '作者', 'why': '理由'},
          ],
          'has_more': false,
        };
      case 'feed.column':
        return <String, dynamic>{
          'ok': true,
          'column': '${params['column'] ?? ''}',
          'books': <Object?>[],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('额度请求卡住 60 秒，首屏卡片也立刻出来（不再等额度）', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final Completer<Map<String, dynamic>> quota = Completer<Map<String, dynamic>>();
    final _StuckBridge bridge = _StuckBridge(quotaCompleter: quota);
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 200));
    expect(find.text('卡住了吗书'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    // 让 5 秒额度超时走完，别留 pending timer。
    await tester.pump(const Duration(seconds: 6));
    quota.complete(<String, dynamic>{'ok': true, 'remaining': 4});
    await tester.pumpAndSettle();
    expect(bridge.feedStartCalls, 1);
  });

  testWidgets('连点 5 次推荐只发一次 zlib.quota（单飞）', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final Completer<Map<String, dynamic>> quota = Completer<Map<String, dynamic>>();
    final _StuckBridge bridge = _StuckBridge(quotaCompleter: quota);
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(MaterialApp(home: FeedScreen(key: key, bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    final int before = bridge.quotaCalls;
    for (int i = 0; i < 5; i++) {
      key.currentState!.refreshQuota();
    }
    await tester.pump();
    expect(bridge.quotaCalls - before, 0, reason: '首屏那次额度请求还在飞，说明单飞生效');
    quota.complete(<String, dynamic>{'ok': true, 'remaining': 4});
    await tester.pumpAndSettle();
    final int afterFirst = bridge.quotaCalls;
    for (int i = 0; i < 5; i++) {
      key.currentState!.refreshQuota();
    }
    await tester.pump();
    expect(bridge.quotaCalls - afterFirst, 1);
    await tester.pumpAndSettle();
  });

  testWidgets('同步永远进行中：先出本地卡片，到 20 秒截止停止轮询，不递归重开', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _StuckBridge bridge = _StuckBridge(
      syncStatus: <Map<String, dynamic>>[
        // 第一次（_ensureSynced）：过期，触发同步。
        <String, dynamic>{
          'ok': true, 'syncing': false, 'age_secs': 99999, 'attempt_age_secs': 99999,
          'last_at': 100, 'sync_done': true, 'failed': <String>[], 'attempt': 0, 'finished_attempt': 0,
        },
        // 之后一直「正在同步」，本次 attempt=7 永不结束。
        <String, dynamic>{
          'ok': true, 'syncing': true, 'step': '正在预热搜索缓存…', 'age_secs': 99999,
          'attempt_age_secs': 0, 'last_at': 100, 'sync_done': true, 'failed': <String>[],
          'attempt': 7, 'finished_attempt': 0,
        },
      ],
      syncStart: <String, dynamic>{'ok': true, 'syncing': true, 'attempt': 7},
    );
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(find.text('卡住了吗书'), findsOneWidget);
    expect(bridge.syncCalls, 1);
    for (int i = 0; i < 30; i++) {
      await tester.pump(const Duration(seconds: 1));
    }
    final int pollsAfterDeadline = bridge.syncStatusCalls;
    for (int i = 0; i < 10; i++) {
      await tester.pump(const Duration(seconds: 1));
    }
    expect(bridge.syncStatusCalls, pollsAfterDeadline, reason: '到截止时间后应停止轮询');
    expect(bridge.syncCalls, 1, reason: '不应递归重新开始同步');
    expect(bridge.feedStartCalls, 1, reason: '不应递归重拉推荐');
    expect(pollsAfterDeadline, lessThan(30));
  });

  testWidgets('旧状态（sync_done=true + 旧 last_at + 本次没结束）不触发递归重拉', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _StuckBridge bridge = _StuckBridge(
      syncStatus: <Map<String, dynamic>>[
        <String, dynamic>{
          'ok': true, 'syncing': false, 'age_secs': 99999, 'attempt_age_secs': 99999,
          'last_at': 100, 'sync_done': true, 'failed': <String>[], 'attempt': 0, 'finished_attempt': 0,
        },
        <String, dynamic>{
          'ok': true, 'syncing': false, 'age_secs': 99999, 'attempt_age_secs': 0,
          'last_at': 100, 'sync_done': true, 'failed': <String>[],
          'attempt': 3, 'finished_attempt': 2, // 本次 attempt=3 还没结束
        },
      ],
      syncStart: <String, dynamic>{'ok': true, 'syncing': true, 'attempt': 3},
    );
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    for (int i = 0; i < 12; i++) {
      await tester.pump(const Duration(seconds: 1));
    }
    expect(bridge.syncCalls, 1);
    expect(bridge.feedStartCalls, 1);
  });

  testWidgets('首屏异常：转圈结束，显示错误并能重试', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _StuckBridge bridge = _StuckBridge(throwOnFeedStart: true);
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(MaterialApp(home: FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.textContaining('加载推荐失败'), findsOneWidget);
    expect(find.byType(CircularProgressIndicator), findsNothing);
    // 重试入口可用（不再被 _loading 挡住）。
    bridge.calls.clear();
    await key.currentState!.refresh();
    await tester.pumpAndSettle();
    expect(bridge.calls.contains('feed.start'), isTrue);
  });
}
