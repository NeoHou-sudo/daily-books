/// v3.6 AC10 文字替换接进阅读页 + AC9 仿真折角退化：
/// 在线章节正文 / 标题 / 目录标题替换、规则变更后重算、仅本书生效、
/// 本地 TXT 用原文重算不重读文件、EPUB 规则下发（假 JS 调用）、PDF 取文替换、
/// 仿真折角交点不合法时退化为整页直出。
import 'dart:convert';
import 'dart:ui' as ui show Canvas;

import 'package:daily_books/reader/epub_pdf_view.dart';
import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/reader/replace_rules.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/reader_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// 假引擎：在线书返回固定章节 / 目录，记下 `sources.content` 被调用了几次。
class _OnlineBridge extends NativeBridge {
  _OnlineBridge() {
    available = true;
  }

  static const String title = '第 1 章 旧标题';
  static const String content = '正文旧词内容。';
  final List<String> calls = <String>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    if (method == 'sources.content') {
      return <String, dynamic>{
        'ok': true,
        'chapter_index': params['chapter_index'] is int ? params['chapter_index'] : 0,
        'title': title,
        'content': content,
        'next_url': '',
      };
    }
    switch (method) {
      case 'sources.book_info':
        return <String, dynamic>{
          'ok': true,
          'book': <String, dynamic>{'title': '测试书', 'total_chapters': 1},
        };
      case 'sources.toc':
        return <String, dynamic>{
          'ok': true,
          'chapters': <Map<String, dynamic>>[
            <String, dynamic>{'index': 0, 'title': title},
          ],
        };
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Map<String, dynamic>>[]};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 假引擎：本地 TXT 返回固定全文，记下 `reader.read_file` 被调用了几次。
class _TxtBridge extends NativeBridge {
  _TxtBridge(this.text) {
    available = true;
  }

  final String text;
  int readFileCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    if (method == 'reader.read_file') {
      readFileCalls++;
      return <String, dynamic>{
        'ok': true,
        'format': 'txt',
        'title': '测试书',
        'text': text,
      };
    }
    return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
  }
}

Widget _app(ReaderScreen screen) {
  return MaterialApp(
    home: SizedBox(
      width: 360,
      height: 640,
      child: MediaQuery(
        data: const MediaQueryData(size: Size(360, 640)),
        child: screen,
      ),
    ),
  );
}

Widget _harness(Widget child) {
  return MaterialApp(
    home: Scaffold(body: SizedBox(width: 320, height: 480, child: child)),
  );
}

Map<String, Object> _rulesPrefs(List<ReplaceRule> rules, {bool enabled = true}) {
  return <String, Object>{
    ReplaceRuleStore.key:
        jsonEncode(ReplaceRuleStore(enabled: enabled, rules: rules).toJson()),
  };
}

/// 打开底部菜单并点「替换」，进入文字替换管理页。
Future<void> _openReplaceRulesPage(WidgetTester tester) async {
  if (find.text('替换').evaluate().isEmpty) {
    // 点中间区域呼出菜单。
    await tester.tapAt(const Offset(180, 320));
    await tester.pumpAndSettle();
  }
  await tester.tap(find.text('替换'));
  await tester.pumpAndSettle();
  expect(find.text('文字替换'), findsOneWidget);
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  group('在线书：正文 / 标题 / 目录标题替换', () {
    testWidgets('章节正文、章节标题、目录标题都按规则替换', (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        kPageTurn: 'scroll',
        ..._rulesPrefs(<ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: '旧词', replacement: '新词', order: 0),
          ReplaceRule(
            id: 'r2',
            pattern: '旧标题',
            replacement: '新标题',
            scopeTitle: true,
            scopeContent: false,
            order: 1,
          ),
        ]),
      });

      await tester.pumpWidget(_app(ReaderScreen(
        bridge: _OnlineBridge(),
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/1',
        chapter: 0,
      )));
      await tester.pumpAndSettle();

      // 章节标题（标题规则）与正文（正文规则）都替换了。
      expect(find.textContaining('新标题'), findsWidgets, reason: '章节标题应替换');
      expect(find.textContaining('新词'), findsWidgets, reason: '正文应替换');
      expect(find.textContaining('旧标题'), findsNothing);
      expect(find.textContaining('旧词'), findsNothing);

      // 目录标题同样替换。
      await tester.tapAt(const Offset(180, 320));
      await tester.pumpAndSettle();
      await tester.tap(find.text('目录'));
      await tester.pumpAndSettle();
      expect(find.textContaining('新标题'), findsWidgets, reason: '目录标题应替换');
      expect(find.textContaining('旧标题'), findsNothing);
    });

    testWidgets('规则变更后清缓存重算：重新拉章节，正文跟着变', (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{kPageTurn: 'scroll'});
      final _OnlineBridge bridge = _OnlineBridge();

      await tester.pumpWidget(_app(ReaderScreen(
        bridge: bridge,
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/1',
        chapter: 0,
      )));
      await tester.pumpAndSettle();
      expect(find.textContaining('旧词'), findsWidgets, reason: '没有规则时正文原样');
      final int before = bridge.calls.where((String m) => m == 'sources.content').length;
      expect(before, 1);

      // 进「替换」页，改规则后返回。
      await _openReplaceRulesPage(tester);
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          const ReplaceRule(id: 'r1', pattern: '旧词', replacement: '新词'),
        ],
      ).persist(prefs);
      await tester.pageBack();
      await tester.pumpAndSettle();

      // 旧缓存清掉后重新拉了章节（多一次 sources.content），正文换成新词。
      final int after = bridge.calls.where((String m) => m == 'sources.content').length;
      expect(after, before + 1, reason: '规则变更后应重新拉当前章');
      expect(find.textContaining('新词'), findsWidgets);
      expect(find.textContaining('旧词'), findsNothing);
    });

    testWidgets('仅本书生效：scope 填 bookUrl，别的书不替换', (WidgetTester tester) async {
      SharedPreferences.setMockInitialValues(<String, Object>{
        kPageTurn: 'scroll',
        ..._rulesPrefs(<ReplaceRule>[
          ReplaceRule(
            id: 'r1',
            pattern: '旧词',
            replacement: '新词',
            scope: 'https://example.com/book/1',
          ),
        ]),
      });

      await tester.pumpWidget(_app(ReaderScreen(
        key: const ValueKey<String>('book1'),
        bridge: _OnlineBridge(),
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/1',
        chapter: 0,
      )));
      await tester.pumpAndSettle();
      expect(find.textContaining('新词'), findsWidgets, reason: '本书命中 scope 要替换');
      expect(find.textContaining('旧词'), findsNothing);

      await tester.pumpWidget(_app(ReaderScreen(
        key: const ValueKey<String>('book2'),
        bridge: _OnlineBridge(),
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/2',
        chapter: 0,
      )));
      await tester.pumpAndSettle();
      expect(find.textContaining('旧词'), findsWidgets, reason: '别的书不命中 scope，原样');
      expect(find.textContaining('新词'), findsNothing);
    });
  });

  group('本地 TXT', () {
    testWidgets('先替换再分章；规则变更后用原文重算，不重读文件',
        (WidgetTester tester) async {
      const String raw = '第一章 旧标题\n正文旧词内容。\n第二章 第二章标题\n第二章正文。\n';
      SharedPreferences.setMockInitialValues(<String, Object>{
        ..._rulesPrefs(<ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: '旧词', replacement: '新词', order: 0),
          ReplaceRule(
            id: 'r2',
            pattern: '旧标题',
            replacement: '新标题',
            scopeTitle: true,
            scopeContent: false,
            order: 1,
          ),
        ]),
      });
      final _TxtBridge bridge = _TxtBridge(raw);

      await tester.pumpWidget(_app(ReaderScreen(
        bridge: bridge,
        book: const <String, dynamic>{
          'file_path': '/tmp/测试书.txt',
          'format': 'txt',
          'title': '测试书',
        },
      )));
      await tester.pumpAndSettle();

      expect(find.textContaining('新词'), findsWidgets, reason: '正文先替换再分页');
      expect(find.textContaining('旧词'), findsNothing);
      expect(bridge.readFileCalls, 1);

      // 目录标题也按标题规则替换。
      await tester.tapAt(const Offset(180, 320));
      await tester.pumpAndSettle();
      await tester.tap(find.text('目录'));
      await tester.pumpAndSettle();
      // 目录里的条目用标题规则替换了（正文里的标题行归正文规则管，这里不动）。
      expect(find.text('第一章 新标题'), findsWidgets);
      // 关掉目录弹层。
      await tester.tapAt(const Offset(180, 20));
      await tester.pumpAndSettle();

      // 进「替换」页改规则后返回：用原文重算，不重读文件。
      await _openReplaceRulesPage(tester);
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      await ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          const ReplaceRule(id: 'r1', pattern: '旧词', replacement: '终词'),
          const ReplaceRule(
            id: 'r2',
            pattern: '旧标题',
            replacement: '新标题',
            scopeTitle: true,
            scopeContent: false,
          ),
        ],
      ).persist(prefs);
      await tester.pageBack();
      await tester.pumpAndSettle();

      expect(find.textContaining('终词'), findsWidgets, reason: '规则变更后重算');
      expect(find.textContaining('新词'), findsNothing);
      expect(bridge.readFileCalls, 1, reason: '重算用原文，不重读文件');
    });
  });

  group('EPUB / PDF', () {
    test('EPUB：setReplaceRules 走假 JS 调用，脚本里带规则 JSON 与 bookKey', () async {
      final String rulesJson = ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          const ReplaceRule(
            id: 'r1',
            pattern: '旧',
            replacement: '新',
            scope: 'https://book.example/1',
          ),
        ],
      ).encodeJson();
      final List<String> scripts = <String>[];
      await sendEpubReplaceRules(
        rulesJson,
        bookKey: 'https://book.example/1',
        runJs: (String script) async => scripts.add(script),
      );
      expect(scripts.length, 1, reason: '假 JS 调用应收到一次下发');
      expect(scripts.single, contains('window.Reader.setReplaceRules'));
      expect(scripts.single, contains(jsonEncode(rulesJson)), reason: '规则 JSON 原样带过去');
      expect(scripts.single, contains(jsonEncode('https://book.example/1')),
          reason: 'bookKey 原样带过去');
      // 带过去的 JSON 能原样解析回来。
      final ReplaceRuleStore parsed = ReplaceRuleStore.fromJson(rulesJson);
      expect(parsed.rules.single.pattern, '旧');
      expect(parsed.rules.single.scope, 'https://book.example/1');
    });

    test('PDF：currentText 用到的取文替换（字面量 / 标题位 / 作用范围 / 坏 JSON）',
        () async {
      final String rulesJson = ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          const ReplaceRule(id: 'r1', pattern: '广告', replacement: ''),
          const ReplaceRule(
            id: 'r2',
            pattern: '旧标题',
            replacement: '新标题',
            scopeTitle: true,
            scopeContent: false,
          ),
        ],
      ).encodeJson();
      expect(
        await applyReplaceRulesToText('第一页广告正文', rulesJson, bookKey: '/tmp/a.pdf'),
        '第一页正文',
      );
      // isTitle 为真时只跑「作用于目录标题」的规则，正文规则不跑。
      expect(
        await applyReplaceRulesToText('旧标题 广告', rulesJson,
            bookKey: '/tmp/a.pdf', isTitle: true),
        '新标题 广告',
      );
      // 坏 JSON / 总开关关着：原样返回。
      expect(await applyReplaceRulesToText('广告', '不是 JSON', bookKey: '/tmp/a.pdf'), '广告');
      expect(
        await applyReplaceRulesToText(
          '广告',
          ReplaceRuleStore(
            enabled: false,
            rules: <ReplaceRule>[
              const ReplaceRule(id: 'r1', pattern: '广告', replacement: ''),
            ],
          ).encodeJson(),
          bookKey: '/tmp/a.pdf',
        ),
        '广告',
      );
      // 仅本书生效：bookKey 不包含 scope 就不替换。
      final String scoped = ReplaceRuleStore(
        enabled: true,
        rules: <ReplaceRule>[
          const ReplaceRule(id: 'r1', pattern: '广告', replacement: '', scope: '/tmp/a.pdf'),
        ],
      ).encodeJson();
      expect(await applyReplaceRulesToText('广告', scoped, bookKey: '/tmp/a.pdf'), '');
      expect(await applyReplaceRulesToText('广告', scoped, bookKey: '/tmp/b.pdf'), '广告');
    });
  });

  group('仿真翻页：折角交点不合法退化为整页直出', () {
    test('交点合法：折角边缘从上边框穿到下边框', () {
      final List<Offset>? hits = simulationFoldBorderIntersections(
        const Offset(100, 0),
        const Offset(90, 240),
        const Offset(100, 480),
        const Size(320, 480),
      );
      expect(hits, isNotNull);
      expect(hits!.length, 2);
      expect(hits.first.dx, moreOrLessEquals(100, epsilon: 0.5));
      expect(hits.first.dy, moreOrLessEquals(0, epsilon: 0.5));
      expect(hits.last.dx, moreOrLessEquals(100, epsilon: 0.5));
      expect(hits.last.dy, moreOrLessEquals(480, epsilon: 0.5));
    });

    test('交点落在页外（起点在页外）不合法', () {
      expect(
        simulationFoldBorderIntersections(
          const Offset(-16, 0),
          const Offset(-16, 240),
          const Offset(-16, 480),
          const Size(320, 480),
        ),
        isNull,
      );
    });

    test('曲线跑出页面不合法（控制点把弧线拉出左边框）', () {
      expect(
        simulationFoldBorderIntersections(
          const Offset(10, 0),
          const Offset(-200, 240),
          const Offset(10, 480),
          const Size(320, 480),
        ),
        isNull,
      );
    });

    test('曲线整段在页内（边框上凑不出两个交点）不合法', () {
      expect(
        simulationFoldBorderIntersections(
          const Offset(100, 100),
          const Offset(110, 240),
          const Offset(100, 380),
          const Size(320, 480),
        ),
        isNull,
      );
    });

    test('SimulationFold.compute：进度两端折角出界返回 null，中途合法', () {
      expect(
        SimulationFold.compute(
            size: const Size(320, 480), progress: 0, direction: 1),
        isNull,
        reason: '刚开始翻（折角还在页外）应判为不合法',
      );
      expect(
        SimulationFold.compute(
            size: const Size(320, 480), progress: 0, direction: -1),
        isNull,
      );
      final SimulationFold? mid = SimulationFold.compute(
          size: const Size(320, 480), progress: 0.5, direction: 1);
      expect(mid, isNotNull);
      expect(mid!.intersections.length, 2);
      expect(
        SimulationFold.compute(
            size: const Size(320, 480), progress: 0.5, direction: -1),
        isNotNull,
      );
    });

    test('交点不合法：绘制器什么都不画（退化为整页直出）', () {
      final _RecordingCanvas canvas = _RecordingCanvas();
      SimulationPainter(progress: 0, direction: 1).paint(canvas, const Size(320, 480));
      expect(canvas.ops, isEmpty, reason: '不合法时不画折角 / 阴影 / 背面');
    });

    test('交点合法：绘制器画出折角', () {
      final _RecordingCanvas canvas = _RecordingCanvas();
      SimulationPainter(progress: 0.5, direction: 1, background: const Color(0xFFF4EFE4))
          .paint(canvas, const Size(320, 480));
      expect(canvas.ops, isNotEmpty);
    });

    testWidgets('仿真拖到折角出界时：不画折角，整页直接铺开', (WidgetTester tester) async {
      await tester.pumpWidget(_harness(PageTurnPage(
        child: const Text('旧页'),
        turn: ReaderPageTurn.simulation,
        pageId: 0,
        background: const Color(0xFFF6F0E4),
        dragging: true,
        dragProgress: 0,
        layoutWidth: 320,
        previewId: 1,
        previewChild: const Text('新页'),
      )));
      final Finder painterFinder = find.descendant(
        of: find.byType(PageTurnPage),
        matching: find.byWidgetPredicate(
            (Widget w) => w is CustomPaint && w.painter is SimulationPainter),
      );
      expect(painterFinder, findsOneWidget);
      final SimulationPainter painter =
          tester.widget<CustomPaint>(painterFinder).painter! as SimulationPainter;
      expect(painter.computeFold(const Size(320, 480)), isNull,
          reason: '进度 0 时折角在页外，交点不合法');
      // 整页直出：两页整页都在树上（不画折角）。
      expect(find.text('旧页'), findsOneWidget);
      expect(find.text('新页'), findsOneWidget);
    });
  });
}

/// 只记录调用、不真画的画布：用来验证「交点不合法时绘制器不画任何东西」。
class _RecordingCanvas implements ui.Canvas {
  final List<String> ops = <String>[];

  @override
  dynamic noSuchMethod(Invocation invocation) {
    ops.add(invocation.memberName.toString());
    return null;
  }
}
