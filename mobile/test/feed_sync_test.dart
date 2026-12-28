import 'dart:async';

import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:daily_books/theme/app_theme.dart' show kWarning;
import 'package:daily_books/widgets/feed_card.dart';
import 'package:flutter/material.dart';
import 'package:flutter/material.dart' show debugPrint;
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：记录调用、按方法名回固定数据。
///
/// [syncAgeSecs] / [syncAttemptAgeSecs] 控制 `zlib.sync_status` 的返回，
/// 用来分别触发「自动同步」和「不需要同步」两条路径。
class _FakeBridge extends NativeBridge {
  _FakeBridge({
    this.phase = 'today',
    this.quota,
    this.freshQuota,
    this.syncAgeSecs,
    this.syncAttemptAgeSecs,
    this.syncing = false,
    this.sourceLabel,
    this.emptyBooks = false,
    this.neverSynced = false,
    this.noBooks = false,
    this.twoColumns = false,
  }) {
    available = true;
  }

  /// v3.8：两个栏目（today + zrec），用来测横向标签切换。
  final bool twoColumns;

  /// v3.8 AC1 测试用：为 true 时 `feed.start` 挂起，直到 [release] 被调用。
  bool holdStart = false;
  Completer<void>? _hold;

  void release() {
    holdStart = false;
    final Completer<void>? pending = _hold;
    _hold = null;
    pending?.complete();
  }

  final String phase;
  final Object? quota;
  /// `zlib.quota`（联网刷新）返回的新额度；null 表示刷新失败。
  final Map<String, dynamic>? freshQuota;
  final Object? syncAgeSecs;
  final Object? syncAttemptAgeSecs;
  final bool syncing;
  final String? sourceLabel;
  final bool emptyBooks;
  /// 引擎不认 zlib.sync_status（老引擎）：从来没有同步过，走「去登录」空态。
  final bool neverSynced;
  /// 推荐流一本文都返回不了：配合「从未同步过」走空态。
  final bool noBooks;

  final List<String> calls = <String>[];
  int startCalls = 0;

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
        return <String, dynamic>{'ok': true, 'configured': quota != null, 'quota': quota};
      case 'zlib.quota':
        final Map<String, dynamic>? fresh = freshQuota;
        if (fresh == null) {
          return <String, dynamic>{'ok': false, 'error': '没网'};
        }
        return <String, dynamic>{'ok': true, ...fresh};
      case 'zlib.sync_status':
        if (neverSynced) {
          return <String, dynamic>{'ok': false, 'error': '方法不存在'};
        }
        return <String, dynamic>{
          'ok': true,
          'syncing': syncing,
          'step': '正在抓取 Z-Library 推荐…',
          'percent': 0,
          'last_at': syncing ? 0 : 100,
          'age_secs': syncAgeSecs,
          'attempt_age_secs': syncAttemptAgeSecs,
          'counts': <String, dynamic>{},
          'failed': <String>[],
          'truncated': false,
          'sync_done': false,
          'quota': quota,
        };
      case 'zlib.sync':
        return <String, dynamic>{'ok': true, 'syncing': true, 'already': false};
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        startCalls++;
        if (holdStart) {
          _hold ??= Completer<void>();
          await _hold!.future;
        }
        if (emptyBooks) {
          return <String, dynamic>{
            'ok': true,
            'session_id': 's1',
            'phase': phase,
            'books': <Object?>[],
            'hidden': 3,
            'has_more': false,
          };
        }
        if (noBooks) {
          return <String, dynamic>{
            'ok': true,
            'session_id': 's1',
            'phase': phase,
            'books': <Object?>[],
            'has_more': false,
          };
        }
        if (twoColumns) {
          return <String, dynamic>{
            'ok': true,
            'session_id': 's1',
            'phase': phase,
            'columns': <Object?>[
              <String, dynamic>{
                'id': 'today',
                'title': '为你推荐',
                'subtitle': '按你的书库口味',
              },
              <String, dynamic>{
                'id': 'zrec',
                'title': 'Z-Library 推荐',
                'subtitle': '按书库种子算的新书',
              },
            ],
            'column': 'today',
            'books': <Object?>[
              <String, dynamic>{
                'title': '今日书0',
                'author': '作者',
                'why': '理由',
                'source_label': 'Z-Library 搜索',
              },
            ],
            'has_more': true,
          };
        }
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': phase,
          'columns': <Object?>[
            <String, dynamic>{
              'id': 'zrec',
              'title': 'Z-Library 推荐',
              'subtitle': '按书库种子算的新书',
            },
          ],
          'column': 'zrec',
          'books': <Object?>[
            <String, dynamic>{
              'title': '首批书0',
              'author': '作者',
              'why': '理由',
              'source_label': sourceLabel ?? 'Z-Library 推荐',
            },
          ],
          'has_more': true,
        };
      case 'feed.column':
        final String id = '${params['column'] ?? ''}';
        return <String, dynamic>{
          'ok': true,
          'column': id,
          'books': <Object?>[
            <String, dynamic>{
              'title': '栏目书-$id',
              'author': '作者',
              'why': '理由',
              'source_label': 'Z-Library 推荐',
            },
          ],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

Widget _app(FeedScreen screen) => MaterialApp(home: screen);

void main() {
  testWidgets('登录或刷新后调 refresh() 会重新拉一次 feed.start', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(syncAgeSecs: 10, syncAttemptAgeSecs: 10);
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(_app(FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(bridge.startCalls, 1);

    // home_shell 在 Z-Library 登录成功后就是走这一行。
    // 换一批期间会显示一直转的圈，pumpAndSettle 等不到静止 → 按帧推。
    await key.currentState!.refresh();
    await tester.pump(const Duration(milliseconds: 200));
    await tester.pump(const Duration(milliseconds: 200));
    expect(bridge.startCalls, 2);
    expect(bridge.calls.where((String m) => m == 'feed.start').length, 2);
  });

  testWidgets('v3.8 AC1：没书时刷新只出现一个转圈', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      noBooks: true,
    );
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(_app(FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.byType(CircularProgressIndicator), findsNothing);

    bridge.holdStart = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    // 右上角按钮、遮罩、中间三个转圈合并成了一个。
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.byType(LinearProgressIndicator), findsNothing);
    expect(find.text('正在换一批…'), findsNothing);

    bridge.release();
    await tester.pumpAndSettle();
    expect(find.byType(CircularProgressIndicator), findsNothing);
  });

  testWidgets('v3.8 AC1：有书时刷新也只出现一个转圈，刷新完恢复', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(syncAgeSecs: 10, syncAttemptAgeSecs: 10);
    final GlobalKey<FeedScreenState> key = GlobalKey<FeedScreenState>();
    await tester.pumpWidget(_app(FeedScreen(key: key, bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('首批书0'), findsOneWidget);

    bridge.holdStart = true;
    unawaited(key.currentState!.shuffleBatch());
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 50));
    // 右上角按钮、遮罩、中间三个转圈合并成了一个。
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(find.byType(LinearProgressIndicator), findsNothing);

    bridge.release();
    await tester.pumpAndSettle();
    expect(find.byType(CircularProgressIndicator), findsNothing);
    expect(find.text('首批书0'), findsOneWidget);
  });

  testWidgets('卡片会显示来源标识（source_label）', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      phase: 'online',
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    final FeedCard card = tester.widget<FeedCard>(find.byType(FeedCard));
    expect(card.sourceLabel, 'Z-Library 推荐');
    // 卡片上显示来源标识；栏标题行也在；v3.8 起栏目做成横向二级类目标签，标签上也有标题。
    expect(find.text('Z-Library 推荐'), findsNWidgets(3));
    expect(find.text('按书库种子算的新书'), findsOneWidget);
  });

  testWidgets('额度浮条：剩 2 本给提醒，剩 0 本用危险色', (WidgetTester tester) async {
    final _FakeBridge two = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      quota: <String, dynamic>{'used': 8, 'limit': 10, 'remaining': 2},
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: two)));
    await tester.pumpAndSettle();
    // v3.7：剩余额度改成悬浮在右侧的浮条，不再占搜索框旁边的一行。
    expect(find.byKey(const Key('feed-quota-floating')), findsOneWidget);
    expect(find.text('还剩 2 本'), findsOneWidget);
    expect(tester.widget<Text>(find.text('还剩 2 本')).style!.color, kWarning);
  });

  testWidgets('额度浮条：剩 0 本用危险色', (WidgetTester tester) async {
    final _FakeBridge none = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      quota: <String, dynamic>{'used': 10, 'limit': 10, 'remaining': 0},
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: none)));
    await tester.pumpAndSettle();
    expect(find.text('还剩 0 本'), findsOneWidget);
    final Color used = tester.widget<Text>(find.text('还剩 0 本')).style!.color!;
    expect(used, const Color(0xFFB3261E));
  });

  testWidgets('进入推荐页会联网刷新额度，浮条显示刷新后的数字', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      quota: <String, dynamic>{'used': 6, 'limit': 10, 'remaining': 4},
      freshQuota: <String, dynamic>{'used': 7, 'limit': 10, 'remaining': 3},
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(bridge.calls, contains('zlib.quota'));
    expect(find.text('还剩 3 本'), findsOneWidget);
  });

  testWidgets('联网刷新失败时保留本地缓存的额度', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      quota: <String, dynamic>{'used': 6, 'limit': 10, 'remaining': 4},
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(bridge.calls, contains('zlib.quota'));
    expect(find.text('还剩 4 本'), findsOneWidget);
  });

  testWidgets('空状态：按同步与否给不同文案与按钮', (WidgetTester tester) async {
    // 没同步过、没卡片 → 「去登录」+ 重试。
    final _FakeBridge fresh = _FakeBridge(neverSynced: true, noBooks: true);
    await tester.pumpWidget(_app(FeedScreen(bridge: fresh)));
    await tester.pumpAndSettle();
    expect(find.text('去登录'), findsOneWidget);
    expect(find.text('重试'), findsOneWidget);
    expect(find.textContaining('还没有推荐内容'), findsOneWidget);
    expect(find.textContaining('先去登录 Z-Library'), findsOneWidget);

  });

  testWidgets('空状态：同步过但被过滤时给筛选说明', (WidgetTester tester) async {
    await tester.pumpWidget(_app(FeedScreen(bridge: _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      phase: 'none',
      emptyBooks: true,
    ))));
    await tester.pumpAndSettle();
    expect(find.textContaining('当前筛选下没有可显示的书'), findsOneWidget);
    expect(find.text('重试'), findsOneWidget);
  });

  testWidgets('v3.8：三个栏目横着排成标签，点标签只显示那一栏', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      syncAgeSecs: 10,
      syncAttemptAgeSecs: 10,
      twoColumns: true,
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    // 两个栏目标签都在第一行（横向），默认显示第一栏的卡片。
    expect(find.byKey(const ValueKey<String>('feed-column-tab-today')), findsOneWidget);
    expect(find.byKey(const ValueKey<String>('feed-column-tab-zrec')), findsOneWidget);
    expect(find.text('今日书0'), findsOneWidget);
    expect(find.text('栏目书-zrec'), findsNothing);
    // 点第二个标签：只显示第二栏，第一栏的卡片不再显示。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-zrec')));
    await tester.pumpAndSettle();
    expect(find.text('栏目书-zrec'), findsOneWidget);
    expect(find.text('今日书0'), findsNothing);
  });
}
