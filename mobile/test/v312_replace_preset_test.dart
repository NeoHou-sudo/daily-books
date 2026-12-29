import 'dart:convert';

import 'package:daily_books/reader/replace_rules.dart';
import 'package:daily_books/screens/replace_rules_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// v3.12 AC2：文字替换页一键「添加广告屏蔽规则」。
///
/// 点一下插入 4 条预设（正则、替换为空、作用于正文、可编辑可关闭）；
/// 已有同名规则时跳过不重复。手机尺寸画布（360×800dp）。
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  /// 用手机尺寸画布（360×800dp）渲染管理页。
  Future<void> pumpScreen(WidgetTester tester,
      {Map<String, Object> initial = const <String, Object>{}}) async {
    tester.view.physicalSize = const Size(360, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    SharedPreferences.setMockInitialValues(initial);
    await tester.pumpWidget(const MaterialApp(home: ReplaceRulesScreen()));
    await tester.pumpAndSettle();
  }

  testWidgets('点「添加广告屏蔽规则」插入 4 条，再点不重复', (WidgetTester tester) async {
    await pumpScreen(tester);

    expect(find.text('还没有替换规则'), findsOneWidget);
    final Finder addButton = find.byKey(const ValueKey<String>('添加广告屏蔽规则'));
    expect(addButton, findsOneWidget);

    await tester.ensureVisible(addButton);
    await tester.tap(addButton);
    await tester.pumpAndSettle();
    expect(find.text('已添加 4 条广告屏蔽规则'), findsOneWidget);

    // 4 条预设规则都在列表里（备注名显示）。
    for (final String name in <String>[
      '本章未完，请点击下一页继续阅读',
      '天才一秒记住 / 首发域名行',
      '手机用户请浏览/访问行',
      '网址行',
    ]) {
      expect(find.text(name), findsOneWidget);
    }
    // 每条都是正则 · 全部书籍 · 正文，且可编辑 / 可删除 / 有开关。
    expect(find.text('正则 · 全部书籍 · 正文'), findsNWidgets(4));
    expect(find.byType(Switch), findsNWidgets(5)); // 1 个总开关 + 4 条规则开关

    // 落盘检查：4 条，字段符合预设。
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReplaceRuleStore store = ReplaceRuleStore.load(prefs);
    expect(store.enabled, isTrue);
    expect(store.rules, hasLength(4));
    final ReplaceRule first = store.rules.first;
    expect(first.isRegex, isTrue);
    expect(first.replacement, isEmpty);
    expect(first.scopeTitle, isFalse);
    expect(first.scopeContent, isTrue);
    expect(first.enabled, isTrue);
    expect(first.order, 0);
    expect(store.rules.map((ReplaceRule r) => r.order).toList(), <int>[0, 1, 2, 3]);
    // 第 1 条预设的查找内容。
    expect(store.rules.first.pattern, r'本章未完[，,]?\s*请?点击下一页继续阅读');

    // 再点一次：同名跳过，不重复。
    // 先等第一条 snack（默认 4 秒）消失，否则第二条 snack 排队不显示。
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    await tester.ensureVisible(addButton);
    await tester.tap(addButton);
    await tester.pumpAndSettle();
    expect(find.text('广告屏蔽规则已经加过了'), findsOneWidget);
    final ReplaceRuleStore again = ReplaceRuleStore.load(prefs);
    expect(again.rules, hasLength(4));
  });

  testWidgets('已有同名规则时只补缺，不重复插入', (WidgetTester tester) async {
    final Map<String, Object> seed = <String, Object>{
      ReplaceRuleStore.key: jsonEncode(ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          // 已有第 1 条预设（同名）。
          ReplaceRule(
            id: 'r0',
            name: '本章未完，请点击下一页继续阅读',
            pattern: '旧查找',
            replacement: 'x',
            order: 0,
          ),
        ],
      ).toJson()),
    };
    await pumpScreen(tester, initial: seed);

    await tester.tap(find.byKey(const ValueKey<String>('添加广告屏蔽规则')));
    await tester.pumpAndSettle();
    expect(find.text('已添加 3 条广告屏蔽规则'), findsOneWidget);

    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReplaceRuleStore store = ReplaceRuleStore.load(prefs);
    // 已有那条保持原样（不被覆盖），只补了 3 条新预设 → 共 4 条。
    expect(store.rules, hasLength(4));
    expect(store.rules.first.name, '本章未完，请点击下一页继续阅读');
    expect(store.rules.first.pattern, '旧查找');
    expect(store.rules.first.replacement, 'x');
  });
}
