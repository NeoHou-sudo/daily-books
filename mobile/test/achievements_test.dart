import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/achievements_screen.dart';
import 'package:daily_books/screens/book_detail_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：按方法名回固定数据，同时记录调用过的参数。
class _FakeBridge extends NativeBridge {
  _FakeBridge() {
    available = true;
  }

  final List<String> calls = <String>[];

  /// 按方法名记录最近一次调用的参数。
  final Map<String, Map<String, dynamic>> lastParams = <String, Map<String, dynamic>>{};

  /// 首次拉取阅读生涯时是否失败（用于验证失败提示与重试）。
  bool failFirstStats = false;
  int statsCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    lastParams[method] = Map<String, dynamic>.from(params);
    switch (method) {
      case 'stats.lifetime':
        statsCalls++;
        if (failFirstStats && statsCalls == 1) {
          return <String, dynamic>{'ok': false, 'error': '数据库里还没有阅读记录'};
        }
        return <String, dynamic>{
          'ok': true,
          'total_seconds': 3900,
          'today_seconds': 1800,
          'streak_days': 7,
          'books_total': 42,
          'books_finished': 9,
          'books_reading': 3,
          'words_read': 1234567,
          'money_saved': 356.8,
          'achievements': <Object?>[
            <String, dynamic>{
              'id': 'time_1h',
              'title': '初读一刻',
              'desc': '累计阅读满 1 小时',
              'unlocked_at': 1798000000.0,
              'progress': 1.0,
              'current': 3900,
              'target': 3600,
            },
            <String, dynamic>{
              'id': 'time_10h',
              'title': '小有坚持',
              'desc': '累计阅读满 10 小时',
              'unlocked_at': 0,
              'progress': 0.6,
              'current': 3900,
              'target': 36000,
            },
            <String, dynamic>{
              'id': 'books_1',
              'title': '第一本',
              'desc': '读完第一本书',
              'unlocked_at': 1798000000.0,
              'progress': 1.0,
              'current': 9,
              'target': 1,
            },
          ],
        };
      case 'bookshelf.fill_price':
        return <String, dynamic>{'ok': true, 'updated': 2, 'failed': 0, 'skipped': 0};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  test('parsePriceOf 认豆瓣与当当两种写法，取不到返回 null', () {
    expect(parsePriceOf('¥71.00'), 71.0);
    expect(parsePriceOf('23.50元'), 23.5);
    expect(parsePriceOf('定价 23.00元'), 23.0);
    expect(parsePriceOf(null), isNull);
    expect(parsePriceOf(''), isNull);
    expect(parsePriceOf('暂无定价'), isNull);
  });

  testWidgets('阅读生涯页显示大数字、徽章与未解锁进度', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(MaterialApp(home: AchievementsScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 四个大数字里的两个主数字与两个小数字。
    expect(find.text('1 小时 5 分'), findsOneWidget);
    expect(find.text('123.46 万字'), findsOneWidget);
    expect(find.text('9 本'), findsOneWidget);
    expect(find.text('¥356.8'), findsOneWidget);
    // 连续天数（0 天也要显示）。
    expect(find.text('连续阅读 7 天'), findsOneWidget);

    // 徽章：已解锁与未解锁的标题都在，未解锁的有进度数字。
    expect(find.text('成就徽章（2/3）· 在读 3 本'), findsOneWidget);
    expect(find.text('初读一刻'), findsOneWidget);
    // 解锁日期按本机时区显示，与测试运行环境的时区有关，只验数量与「解锁于」字样。
    expect(find.textContaining('解锁于'), findsNWidgets(2));
    expect(find.text('小有坚持'), findsOneWidget);
    expect(find.text('累计阅读满 10 小时'), findsOneWidget);
    expect(find.text('3900 / 36000'), findsOneWidget);
    expect(find.byType(LinearProgressIndicator), findsNWidgets(3));

    // 底部说明与补价按钮（按钮在折叠线以下，先滑到底）。
    expect(
      find.textContaining('字数自 v3.2 起统计'),
      findsOneWidget,
    );
    await tester.drag(find.byType(ListView), const Offset(0, -800));
    await tester.pumpAndSettle();
    expect(find.text('补全书价'), findsOneWidget);
    expect(bridge.calls, contains('stats.lifetime'));
  });

  testWidgets('点补全书价后按返回值提示补了多少本', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(MaterialApp(home: AchievementsScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 补价按钮在页面底部，先滑到底。
    await tester.drag(find.byType(ListView), const Offset(0, -800));
    await tester.pumpAndSettle();
    await tester.tap(find.text('补全书价'));
    await tester.pumpAndSettle();

    expect(bridge.calls, contains('bookshelf.fill_price'));
    // 补价请求要带 limit。
    expect(bridge.lastParams['bookshelf.fill_price']?['limit'], 10);
    expect(find.text('补价中…'), findsNothing);
    expect(find.text('补了 2 本，失败 0 本'), findsOneWidget);
    // 补完后再拉一次阅读生涯。
    expect(bridge.statsCalls, 2);
  });

  testWidgets('拉取失败时显示中文原因与重试按钮', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge()..failFirstStats = true;
    await tester.pumpWidget(MaterialApp(home: AchievementsScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('阅读生涯暂时不可用'), findsOneWidget);
    expect(find.text('数据库里还没有阅读记录'), findsOneWidget);
    expect(find.text('重试'), findsOneWidget);

    await tester.tap(find.text('重试'));
    await tester.pumpAndSettle();
    expect(find.text('连续阅读 7 天'), findsOneWidget);
  });

  testWidgets('引擎不可用时给出中文说明而不是崩溃', (WidgetTester tester) async {
    await tester.pumpWidget(MaterialApp(home: const AchievementsScreen()));
    await tester.pumpAndSettle();
    expect(find.text('阅读生涯暂时不可用'), findsOneWidget);
    expect(find.textContaining('本机引擎未加载'), findsOneWidget);
    expect(find.text('重试'), findsNothing);
  });

  testWidgets('连续天数为 0 时火焰条仍显示', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(MaterialApp(home: AchievementsScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.byIcon(Icons.local_fire_department), findsOneWidget);
    expect(find.text('连续阅读 7 天'), findsOneWidget);
  });
}