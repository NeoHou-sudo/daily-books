import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/zlib_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：记录调用、按方法名回固定数据。
///
/// [switches] 是 `settings.get` 返回的开关表；为 null 时测试要看默认值。
class _FakeBridge extends NativeBridge {
  _FakeBridge({this.switches}) {
    available = true;
  }

  final Map<String, dynamic>? switches;
  final List<String> calls = <String>[];
  final List<Map<String, dynamic>> updates = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> clears = <Map<String, dynamic>>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    switch (method) {
      case 'zlib.status':
        return <String, dynamic>{
          'ok': true,
          'configured': false,
          'email': '',
          'address': '',
          'address_source': '',
          'quota': null,
        };
      case 'zlib.quota':
        return <String, dynamic>{'ok': true, 'used': 0, 'limit': 10, 'remaining': 10};
      case 'settings.get':
        return <String, dynamic>{
          'ok': true,
          'settings': switches ?? <String, dynamic>{},
        };
      case 'settings.update':
        updates.add(Map<String, dynamic>.from(params));
        return <String, dynamic>{'ok': true};
      case 'privacy.clear_history':
        clears.add(Map<String, dynamic>.from(params));
        return <String, dynamic>{
          'ok': true,
          'removed': <String, dynamic>{
            'downloads': 3,
            'booklists': 2,
            'search': 5,
            'reading_sessions': 0,
          },
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

Widget _app(Widget page) => MaterialApp(home: page);

/// 把「授权与隐私」卡片滚进视口。
Future<void> _showPrivacyCard(WidgetTester tester) async {
  await tester.dragUntilVisible(
    find.text('授权与隐私'),
    find.byType(ListView),
    const Offset(0, -300),
  );
  await tester.pumpAndSettle();
}

void main() {
  testWidgets('四个开关写 settings.update 的键名正确', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(_app(ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await _showPrivacyCard(tester);

    // 默认值：三个授权开关开，记录搜索关，隐藏 CBZ 关。
    expect(tester.widget<SwitchListTile>(
            find.widgetWithText(SwitchListTile, '读取我的书库'))
        .value, true);
    expect(tester.widget<SwitchListTile>(
            find.widgetWithText(SwitchListTile, '记录搜索关键词'))
        .value, false);
    expect(tester.widget<SwitchListTile>(
            find.widgetWithText(SwitchListTile, '隐藏 CBZ 漫画'))
        .value, false);

    // 关掉「读取下载历史」→ 只写它自己那个键。
    await tester.tap(find.widgetWithText(SwitchListTile, '读取下载历史'));
    await tester.pumpAndSettle();
    expect(bridge.updates.length, 1);
    expect(bridge.updates.single, <String, dynamic>{'zlib_allow_downloads': false});

    // 打开「隐藏 CBZ 漫画」→ 键名是 zlib_hide_cbz。
    await tester.tap(find.widgetWithText(SwitchListTile, '隐藏 CBZ 漫画'));
    await tester.pumpAndSettle();
    expect(bridge.updates.last, <String, dynamic>{'zlib_hide_cbz': true});

    // 打开「记录搜索关键词」→ 键名是 zlib_record_search。
    await tester.tap(find.widgetWithText(SwitchListTile, '记录搜索关键词'));
    await tester.pumpAndSettle();
    expect(bridge.updates.last, <String, dynamic>{'zlib_record_search': true});
  });

  testWidgets('四个开关会读 settings.get 里的已有值', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(switches: <String, dynamic>{
      'zlib_allow_library': false,
      'zlib_hide_cbz': true,
    });
    await tester.pumpWidget(_app(ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await _showPrivacyCard(tester);

    expect(tester.widget<SwitchListTile>(
            find.widgetWithText(SwitchListTile, '读取我的书库'))
        .value, false);
    expect(tester.widget<SwitchListTile>(
            find.widgetWithText(SwitchListTile, '隐藏 CBZ 漫画'))
        .value, true);
  });

  testWidgets('成人开关与词表已下线：页面上不再出现', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(_app(ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await _showPrivacyCard(tester);

    // 开关：隐藏 18+ 不再显示。
    expect(find.widgetWithText(SwitchListTile, '隐藏 18+ 内容'), findsNothing);
    expect(find.textContaining('查看词表'), findsNothing);
    expect(find.textContaining('中文：略'), findsNothing);
    expect(find.textContaining('英文：erotica'), findsNothing);
    // CBZ 开关保留。
    expect(find.widgetWithText(SwitchListTile, '隐藏 CBZ 漫画'), findsOneWidget);
    expect(bridge.updates.isEmpty, isTrue);
  });

  testWidgets('清除历史弹窗：勾选什么就删什么', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(_app(ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await _showPrivacyCard(tester);

    await tester.tap(find.text('清除已保存的历史'));
    await tester.pumpAndSettle();

    // 默认前三项全勾，阅读生涯统计不勾。
    await tester.tap(find.text('清除'));
    await tester.pumpAndSettle();
    expect(bridge.clears.length, 1);
    expect(bridge.clears.single['targets'], <String>['downloads', 'booklists', 'search']);

    // 勾上阅读生涯统计 → targets 多一项。
    await tester.tap(find.text('清除已保存的历史'));
    await tester.pumpAndSettle();
    await tester.tap(find.textContaining('同时清空阅读生涯统计'));
    await tester.pumpAndSettle();
    await tester.tap(find.text('清除'));
    await tester.pumpAndSettle();
    expect(bridge.clears.last['targets'],
        <String>['downloads', 'booklists', 'search', 'reading_sessions']);

    // 全部取消勾选 → 不调接口，只提示。
    await tester.tap(find.text('清除已保存的历史'));
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(CheckboxListTile, '下载记录').last);
    await tester.tap(find.widgetWithText(CheckboxListTile, '每日书单').last);
    await tester.tap(find.widgetWithText(CheckboxListTile, '搜索记录').last);
    await tester.pumpAndSettle();
    await tester.tap(find.text('清除'));
    await tester.pumpAndSettle();
    expect(bridge.clears.length, 2);
  });

  testWidgets('搜索过滤提示只提 CBZ，不再提 18+', (WidgetTester tester) async {
    // kPrivacySwitches 里不含 zlib_hide_adult（开关数从 5 降到 4）。
    expect(kPrivacySwitches.length, 4);
    expect(kPrivacySwitches.map((e) => e.$2).toList(),
        <String>[
          'zlib_allow_library',
          'zlib_allow_downloads',
          'zlib_record_search',
          'zlib_hide_cbz',
        ]);
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(_app(ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await _showPrivacyCard(tester);
    expect(find.widgetWithText(SwitchListTile, '隐藏 CBZ 漫画'), findsOneWidget);
    expect(find.widgetWithText(SwitchListTile, '隐藏 18+ 内容'), findsNothing);
  });
}