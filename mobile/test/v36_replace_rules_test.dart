import 'dart:convert';

import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';
import 'package:daily_books/local/local_client.dart';
import 'package:daily_books/reader/replace_rules.dart';
import 'package:daily_books/screens/replace_rules_screen.dart';
import 'package:daily_books/screens/settings_screen.dart';
import 'package:daily_books/theme/app_prefs.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// v3.6 AC10 文字替换：规则模块纯函数 + 管理页冒烟。
///
/// 只测「规则模块 + 管理页」：正文接入（reader_screen / page_turn / epub_pdf_view）
/// 由后续步骤统一做，不在这里断言。
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  group('applyReplaceRules', () {
    test('字面量替换用 replaceAll，不带正则语义', () async {
      final ReplaceRule rule = ReplaceRule(id: 'r1', pattern: 'a.c', replacement: 'x');
      final ReplaceResult result = await applyReplaceRules(
        'a.c ab c A.C',
        <ReplaceRule>[rule],
        bookKey: '',
      );
      expect(result.text, 'x ab c A.C');
      expect(result.effectiveIds, <String>['r1']);
      expect(result.skipped, isEmpty);
    });

    test('正则替换 + 分组引用', () async {
      final ReplaceRule rule = ReplaceRule(
        id: 'r1',
        pattern: r'第(\d+)章',
        replacement: r'CH$1',
        isRegex: true,
      );
      final ReplaceResult result = await applyReplaceRules(
        '第12章 正文',
        <ReplaceRule>[rule],
        bookKey: '',
      );
      expect(result.text, 'CH12 正文');
    });

    test('scope 留空对全部书籍生效', () async {
      final ReplaceRule rule = ReplaceRule(id: 'r1', pattern: '广告', replacement: '');
      final ReplaceResult result = await applyReplaceRules(
        '正文含广告',
        <ReplaceRule>[rule],
        bookKey: 'https://book.example/123',
      );
      expect(result.text, '正文含');
    });

    test('scope 非空：bookKey 包含才生效，不包含就跳过', () async {
      final ReplaceRule rule = ReplaceRule(
        id: 'r1',
        pattern: '广告',
        replacement: '',
        scope: 'https://book.example/123',
      );
      final ReplaceResult hit = await applyReplaceRules(
        '广告',
        <ReplaceRule>[rule],
        bookKey: 'https://book.example/123',
      );
      expect(hit.text, '');
      expect(hit.effectiveIds, <String>['r1']);

      final ReplaceResult miss = await applyReplaceRules(
        '广告',
        <ReplaceRule>[rule],
        bookKey: 'https://book.example/999',
      );
      expect(miss.text, '广告');
      expect(miss.effectiveIds, isEmpty);
      expect(miss.skipped, <String>['r1']);
    });

    test('excludeScope 命中即本条跳过', () async {
      final ReplaceRule rule = ReplaceRule(
        id: 'r1',
        pattern: '广告',
        replacement: '',
        excludeScope: 'example.org',
      );
      final ReplaceResult result = await applyReplaceRules(
        '广告',
        <ReplaceRule>[rule],
        bookKey: 'https://example.org/1',
      );
      expect(result.text, '广告');
      expect(result.skipped, <String>['r1']);
    });

    test('按 order 顺序执行（不是列表顺序）', () async {
      final ReplaceRule later = ReplaceRule(
        id: 'later',
        pattern: 'AB',
        replacement: 'B',
        order: 1,
      );
      final ReplaceRule earlier = ReplaceRule(
        id: 'earlier',
        pattern: 'A',
        replacement: 'B',
        order: 0,
      );
      // 故意以反序传入：earlier（order 0）必须先跑，把 A 换成 B，再让 AB -> B。
      final ReplaceResult result = await applyReplaceRules(
        'A',
        <ReplaceRule>[later, earlier],
        bookKey: '',
      );
      expect(result.text, 'B');
      expect(result.effectiveIds, <String>['earlier', 'later']);
    });

    test('空 pattern / 单条开关关着的规则不执行', () async {
      final ReplaceRule blank = ReplaceRule(id: 'r0', pattern: '');
      final ReplaceRule off = ReplaceRule(id: 'r1', pattern: 'x', enabled: false);
      final ReplaceRule on = ReplaceRule(id: 'r2', pattern: 'x', replacement: 'y');
      final ReplaceResult result = await applyReplaceRules(
        'xx',
        <ReplaceRule>[blank, off, on],
        bookKey: '',
      );
      expect(result.text, 'yy');
      expect(result.effectiveIds, <String>['r2']);
    });

    test('isTitle 只看 scopeTitle，正文只看 scopeContent', () async {
      final ReplaceRule titleOnly = ReplaceRule(
        id: 't',
        pattern: '目录',
        replacement: '章节',
        scopeTitle: true,
        scopeContent: false,
      );
      final ReplaceRule contentOnly = ReplaceRule(
        id: 'c',
        pattern: '正文',
        replacement: '内容',
        scopeTitle: false,
        scopeContent: true,
      );
      final ReplaceRule both = ReplaceRule(
        id: 'b',
        pattern: '章',
        replacement: '节',
        scopeTitle: true,
        scopeContent: true,
      );
      final List<ReplaceRule> rules = <ReplaceRule>[titleOnly, contentOnly, both];

      final ReplaceResult title = await applyReplaceRules(
        '目录 正文 章',
        rules,
        bookKey: '',
        isTitle: true,
      );
      // 规则 t 把「目录」换成「章节」，紧接着规则 b 再把「章」换成「节」，
      // 所以最终是「节节」（顺序执行 + 结果叠加，符合开源阅读的行为）。
      expect(title.text, '节节 正文 节');
      expect(title.effectiveIds, <String>['t', 'b']);
      expect(title.skipped, <String>['c']);

      final ReplaceResult content = await applyReplaceRules(
        '目录 正文 章',
        rules,
        bookKey: '',
        isTitle: false,
      );
      expect(content.text, '目录 内容 节');
      expect(content.effectiveIds, <String>['c', 'b']);
      expect(content.skipped, <String>['t']);
    });

    test('空文本与空规则列表原样返回', () async {
      final ReplaceRule rule = ReplaceRule(id: 'r1', pattern: 'a', replacement: 'b');
      final ReplaceResult empty =
          await applyReplaceRules('', <ReplaceRule>[rule], bookKey: '');
      expect(empty.text, '');
      final ReplaceResult noRules =
          await applyReplaceRules('abc', <ReplaceRule>[], bookKey: '');
      expect(noRules.text, 'abc');
      expect(noRules.effectiveIds, isEmpty);
    });
  });

  group('validateReplaceRule', () {
    test('非法正则给出带规则名的中文提示', () {
      final ReplaceRule rule = ReplaceRule(
        id: 'r1',
        name: '去广告',
        pattern: '(未闭合',
        isRegex: true,
      );
      final ReplaceRuleValidation result = validateReplaceRule(rule);
      expect(result.ok, isFalse);
      expect(result.message, contains('去广告'));
      expect(result.message, contains('规则'));
    });

    test('后行断言 (?<= 与 (?<! 被提示不支持', () {
      final ReplaceRuleValidation behind = validateReplaceRule(ReplaceRule(
        id: 'r1',
        name: '反查',
        pattern: r'(?<=广告)',
        isRegex: true,
      ));
      expect(behind.ok, isFalse);
      expect(behind.message, contains('反查'));
      expect(behind.message, contains('(?<='));

      final ReplaceRuleValidation not = validateReplaceRule(ReplaceRule(
        id: 'r2',
        name: '反查2',
        pattern: r'(?<!正文)',
        isRegex: true,
      ));
      expect(not.ok, isFalse);
      expect(not.message, contains('反查2'));
      expect(not.message, contains('(?<!'));
    });

    test('合法正则与非正则规则都通过校验', () {
      expect(validateReplaceRule(ReplaceRule(
        id: 'r1',
        name: '合法',
        pattern: r'\d+',
        isRegex: true,
      )).ok, isTrue);
      expect(validateReplaceRule(ReplaceRule(id: 'r2', pattern: '??')).ok, isTrue);
    });
  });

  group('ReplaceRuleStore', () {
    test('空存储读取返回全开 + 空规则', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReplaceRuleStore store = ReplaceRuleStore.load(prefs);
      expect(store.enabled, isTrue);
      expect(store.rules, isEmpty);
      expect(store.hasActiveRules, isFalse);
    });

    test('持久化后重新读取字段一致', () async {
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      final ReplaceRuleStore store = ReplaceRuleStore(
        enabled: false,
        rules: <ReplaceRule>[
          ReplaceRule(
            id: 'r1',
            name: '去广告行',
            pattern: r'本章未完.*',
            replacement: '',
            isRegex: true,
            scope: 'example.com',
            excludeScope: 'ban',
            scopeTitle: true,
            scopeContent: true,
            enabled: true,
            order: 3,
          ),
        ],
      );
      await store.persist(prefs);

      final ReplaceRuleStore reloaded = ReplaceRuleStore.load(prefs);
      expect(reloaded.enabled, isFalse);
      expect(reloaded.rules, hasLength(1));
      final ReplaceRule rule = reloaded.rules.first;
      expect(rule.id, 'r1');
      expect(rule.name, '去广告行');
      expect(rule.pattern, r'本章未完.*');
      expect(rule.isRegex, isTrue);
      expect(rule.scope, 'example.com');
      expect(rule.excludeScope, 'ban');
      expect(rule.scopeTitle, isTrue);
      expect(rule.scopeContent, isTrue);
      expect(rule.order, 3);
    });

    test('坏数据容错：顶层不是对象 / rules 不是数组 / 单条缺 id 都丢弃', () {
      expect(ReplaceRuleStore.fromJson('不是 JSON {').rules, isEmpty);
      expect(ReplaceRuleStore.fromJson(<String, Object>{}).rules, isEmpty);
      expect(ReplaceRuleStore.fromJson(<String, Object>{'rules': '不是数组'}).rules, isEmpty);
      expect(ReplaceRuleStore.fromJson(<String, Object>{'enabled': '不是布尔'}).enabled, isTrue);

      final ReplaceRuleStore partial = ReplaceRuleStore.fromJson(<String, Object>{
        'rules': <Object>[
          <String, Object>{'id': 'ok', 'pattern': 'x'},
          <String, Object>{'pattern': 'no-id'},
          '不是对象',
          <String, Object>{},
        ],
      });
      expect(partial.rules, hasLength(1));
      expect(partial.rules.single.id, 'ok');
    });

    test('导入导出：导出再导入字段一致，坏文本返回 null', () {
      final ReplaceRuleStore source = ReplaceRuleStore(
        enabled: false,
        rules: <ReplaceRule>[
          ReplaceRule(id: 'r1', name: '规则一', pattern: 'a', isRegex: true, order: 1),
        ],
      );
      final String exported = source.exportJson();
      final ReplaceRuleStore imported = ReplaceRuleStore.importJson(exported)!;
      expect(imported.enabled, isFalse);
      expect(imported.rules.single.id, 'r1');
      expect(imported.rules.single.isRegex, isTrue);
      expect(imported.rules.single.order, 1);

      expect(ReplaceRuleStore.importJson('这不是 JSON'), isNull);
      expect(ReplaceRuleStore.importJson('<String, Object>{\'a\': 1}'), isNull);
      expect(ReplaceRuleStore.importJson('"只是一个字符串"'), isNull);
      expect(ReplaceRuleStore.importJson('{"no_rules": 1}'), isNull);
    });
  });

  group('rulesForBook（v3.12 AC1：同步给开源阅读的书内规则）', () {
    const String bookKey = '/data/user/0/com.neo.dailybooks/files/legado/测试书.txt';
    const String title = '测试书';

    test('总开关关掉 → 空', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        enabled: false,
        rules: <ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: 'a', scopeContent: true),
        ],
      );
      expect(store.rulesForBook(bookKey: bookKey, title: title), isEmpty);
    });

    test('单条开关关着 / 不作用于正文也不作用于标题 → 不入选', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'off', pattern: 'a', enabled: false, scopeContent: true),
          ReplaceRule(id: 'noScope', pattern: 'b', scopeTitle: false, scopeContent: false),
          ReplaceRule(id: 'on', pattern: 'c', scopeContent: true),
        ],
      );
      final List<ReplaceRule> result = store.rulesForBook(bookKey: bookKey, title: title);
      expect(result.map((ReplaceRule r) => r.id).toList(), <String>['on']);
    });

    test('scope 留空 = 全部书籍', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[ReplaceRule(id: 'r1', pattern: 'a', scopeContent: true)],
      );
      expect(store.rulesForBook(bookKey: bookKey, title: title), hasLength(1));
    });

    test('scope 命中文件路径 → 入选', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: 'a', scope: '/files/legado/测试书.txt', scopeContent: true),
        ],
      );
      expect(store.rulesForBook(bookKey: bookKey, title: title), hasLength(1));
      // 不命中其它书 → 空。
      expect(
        store.rulesForBook(bookKey: '/other/书.txt', title: '别的书'),
        isEmpty,
      );
    });

    test('scope 命中书名 → 入选', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: 'a', scope: '测试书', scopeContent: true),
        ],
      );
      expect(store.rulesForBook(bookKey: bookKey, title: title), hasLength(1));
    });

    test('excludeScope 命中（文件路径或书名）→ 跳过', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'path', pattern: 'a', excludeScope: '/files/legado/', scopeContent: true),
          ReplaceRule(id: 'byTitle', pattern: 'b', excludeScope: '测试书', scopeContent: true),
          ReplaceRule(id: 'ok', pattern: 'c', excludeScope: '别家的书', scopeContent: true),
        ],
      );
      final List<ReplaceRule> result = store.rulesForBook(bookKey: bookKey, title: title);
      expect(result.map((ReplaceRule r) => r.id).toList(), <String>['ok']);
    });

    test('标题 + 正文开关：只作用于标题或正文的都入选（只要有一个开）', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'title', pattern: 'a', scopeTitle: true, scopeContent: false),
          ReplaceRule(id: 'content', pattern: 'b', scopeTitle: false, scopeContent: true),
          ReplaceRule(id: 'both', pattern: 'c', scopeTitle: true, scopeContent: true),
        ],
      );
      expect(store.rulesForBook(bookKey: bookKey, title: title), hasLength(3));
    });

    test('按 order 升序排序（不是列表顺序）', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'later', pattern: 'a', scopeContent: true, order: 2),
          ReplaceRule(id: 'first', pattern: 'b', scopeContent: true, order: 0),
          ReplaceRule(id: 'middle', pattern: 'c', scopeContent: true, order: 1),
        ],
      );
      expect(
        store.rulesForBook(bookKey: bookKey, title: title).map((ReplaceRule r) => r.id).toList(),
        <String>['first', 'middle', 'later'],
      );
    });
  });

  group('ReplaceRulesScreen 管理页', () {
    Future<void> pumpScreen(
      WidgetTester tester, {
      Map<String, Object> initial = const <String, Object>{},
    }) async {
      SharedPreferences.setMockInitialValues(initial);
      await tester.pumpWidget(MaterialApp(home: const ReplaceRulesScreen()));
      await tester.pumpAndSettle();
    }

    testWidgets('空态渲染，新增 / 导入 / 导出按钮都能点', (WidgetTester tester) async {
      await pumpScreen(tester);
      expect(find.text('文字替换'), findsOneWidget);
      expect(find.text('启用文字替换'), findsOneWidget);
      expect(find.text('还没有替换规则'), findsOneWidget);
      // 空态下列表操作按钮不存在，不出现误点。
      expect(find.text('删除'), findsNothing);

      expect(find.byKey(const ValueKey<String>('新增规则')), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('导入规则')), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('导出规则')), findsOneWidget);

      // 新增对话框：字段齐全，查找为空时保存被禁用。
      await tester.tap(find.byKey(const ValueKey<String>('新增规则')));
      await tester.pumpAndSettle();
      expect(find.text('新增替换规则'), findsOneWidget);
      expect(find.text('查找（普通文字）'), findsOneWidget);
      expect(find.text('替换为'), findsOneWidget);
      expect(find.text('按正则匹配'), findsOneWidget);
      expect(find.text('作用范围'), findsOneWidget);
      expect(find.text('排除范围（命中就不替换）'), findsOneWidget);
      expect(find.text('作用于目录标题'), findsOneWidget);
      expect(find.text('作用于正文'), findsOneWidget);
      expect(find.text('查找内容不能为空。'), findsOneWidget);
      final Finder saveDisabled = find.byKey(const ValueKey<String>('保存规则'));
      expect(saveDisabled, findsOneWidget);
      final FilledButton saveButton = tester.widget(saveDisabled);
      expect(saveButton.onPressed, isNull);

      // 填好查找后保存被允许。
      await tester.enterText(find.byType(TextField).at(1), '广告');
      await tester.pumpAndSettle();
      expect(find.text('查找内容不能为空。'), findsNothing);
      final FilledButton saveEnabled = tester.widget(saveDisabled);
      expect(saveEnabled.onPressed, isNotNull);
      await tester.tap(saveDisabled);
      await tester.pumpAndSettle();
      expect(find.text('已新增规则'), findsOneWidget);
      expect(find.text('广告'), findsWidgets);
    });

    testWidgets('列表渲染开关 / 编辑 / 删除 / 上移下移，上下移后顺序持久化',
        (WidgetTester tester) async {
      final Map<String, Object> seed = <String, Object>{
        ReplaceRuleStore.key: jsonEncode(ReplaceRuleStore(
          enabled: true,
          rules: <ReplaceRule>[
            ReplaceRule(id: 'r1', name: '规则一', pattern: 'a', order: 0),
            ReplaceRule(id: 'r2', name: '规则二', pattern: 'b', order: 1),
            ReplaceRule(id: 'r3', name: '规则三', pattern: 'c', order: 2),
          ],
        ).toJson()),
      };
      SharedPreferences.setMockInitialValues(seed);

      await tester.pumpWidget(MaterialApp(home: const ReplaceRulesScreen()));
      await tester.pumpAndSettle();

      expect(find.text('规则一'), findsOneWidget);
      expect(find.text('规则二'), findsOneWidget);
      expect(find.text('规则三'), findsOneWidget);
      expect(find.text('普通文字 · 全部书籍 · 正文'), findsNWidgets(3));
      expect(find.byKey(const ValueKey<String>('编辑0')), findsOneWidget);
      expect(find.byKey(const ValueKey<String>('删除2')), findsOneWidget);
      // 首条不能上移，末条不能下移。
      final IconButton up0 = tester.widget(find.byKey(const ValueKey<String>('上移0')));
      expect(up0.onPressed, isNull);
      final IconButton down2 = tester.widget(find.byKey(const ValueKey<String>('下移2')));
      expect(down2.onPressed, isNull);

      // 把第一条下移一位，并确认落盘后的顺序。
      await tester.tap(find.byKey(const ValueKey<String>('下移0')));
      await tester.pumpAndSettle();
      final SharedPreferences store = await SharedPreferences.getInstance();
      final ReplaceRuleStore reloaded = ReplaceRuleStore.load(store);
      expect(reloaded.rules.map((ReplaceRule r) => r.id).toList(), <String>['r2', 'r1', 'r3']);
      expect(reloaded.rules.map((ReplaceRule r) => r.order).toList(), <int>[0, 1, 2]);
      // 界面也同步了：现在是「规则二」在最上。
      expect(find.text('规则二'), findsOneWidget);

      // 删除末条：剩余两条重新编号。
      await tester.tap(find.byKey(const ValueKey<String>('删除2')));
      await tester.pumpAndSettle();
      final ReplaceRuleStore afterDelete = ReplaceRuleStore.load(store);
      expect(afterDelete.rules.map((ReplaceRule r) => r.id).toList(), <String>['r2', 'r1']);
      expect(afterDelete.rules.map((ReplaceRule r) => r.order).toList(), <int>[0, 1]);

      // 导入对话框可打开、可取消。
      await tester.tap(find.byKey(const ValueKey<String>('导入规则')));
      await tester.pumpAndSettle();
      expect(find.text('导入替换规则'), findsOneWidget);
      await tester.tap(find.text('取消'));
      await tester.pumpAndSettle();
      expect(find.text('导入替换规则'), findsNothing);
    });

    testWidgets('导入无效 JSON 给出中文提示', (WidgetTester tester) async {
      await pumpScreen(tester);
      await tester.tap(find.byKey(const ValueKey<String>('导入规则')));
      await tester.pumpAndSettle();
      await tester.enterText(find.byType(TextField), '这不是 JSON');
      await tester.tap(find.byKey(const ValueKey<String>('确认导入')));
      await tester.pumpAndSettle();
      expect(find.text('导入失败：粘贴的内容不是有效的规则 JSON'), findsOneWidget);
    });
  });

  group('设置页入口', () {
    testWidgets('阅读体验分组里有文字替换一行，点开进管理页',
        (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{});
      await tester.pumpWidget(MaterialApp(
        home: FutureBuilder<AppPrefs>(
          future: AppPrefs.load(),
          builder: (BuildContext context, AsyncSnapshot<AppPrefs> snapshot) {
            final AppPrefs? prefs = snapshot.data;
            if (prefs == null) return const SizedBox.shrink();
            return AppPrefsScope(
              prefs: prefs,
              child: SettingsScreen(
                client: LocalClient(LocalEngine(_MemoryStore())),
              ),
            );
          },
        ),
      ));
      await tester.pumpAndSettle();

      expect(find.text('阅读体验'), findsNWidgets(2));
      expect(find.text('文字替换'), findsOneWidget);
      expect(find.text('把书里的广告行、乱码符号替换掉（本地书、在线书都生效）'), findsOneWidget);

      await tester.tap(find.text('文字替换'));
      await tester.pumpAndSettle();
      expect(find.text('启用文字替换'), findsOneWidget);
      expect(find.text('还没有替换规则'), findsOneWidget);
    });
  });
}

/// 设置页冒烟用的内存版状态存储（与 settings_pages_test.dart 同一套做法）。
class _MemoryStore implements StateStore {
  Map<String, dynamic>? _state;

  @override
  Map<String, dynamic>? load() => _state;

  @override
  void save(Map<String, dynamic> state) {
    _state = state;
  }
}