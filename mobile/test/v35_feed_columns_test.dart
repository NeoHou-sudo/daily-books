import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:daily_books/widgets/feed_card.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：按 v3.5 栏目化契约回数据（`feed.start` 带 `columns`，`feed.column` 分页）。
///
/// [columns] 给栏协议；[pageBooks] 按「栏 → 每页书名」给分页数据；
/// [failColumn] 让某栏请求失败（中文报错），用来验「一栏失败不影响别的栏」。
class _FakeBridge extends NativeBridge {
  _FakeBridge({
    this.columns,
    this.pageBooks,
    this.firstColumnBooks,
    this.failColumn,
    this.warming = false,
  }) {
    available = true;
  }

  final List<Map<String, dynamic>>? columns;
  final Map<String, List<List<String>>>? pageBooks;
  final List<String>? firstColumnBooks;
  final String? failColumn;
  final bool warming;

  /// 书单里带 `why_source: llm`（前端要显示「AI 补充」小标记）。
  bool llmWhy = false;

  int resetCalls = 0;
  final List<Map<String, dynamic>> startParams = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> columnParams = <Map<String, dynamic>>[];
  final List<String> calls = <String>[];
  final Map<String, int> _page = <String, int>{};

  static const List<Map<String, dynamic>> sixColumns = <Map<String, dynamic>>[
    <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': '按你的书库口味'},
    <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': '按书库种子算的新书'},
    <String, dynamic>{'id': 'douban', 'title': '豆瓣榜单', 'subtitle': '历史 / 小说 / 文学'},
    <String, dynamic>{'id': 'complete', 'title': 'Z-Library 全本', 'subtitle': '全本 / 全集 / 完结'},
    <String, dynamic>{'id': 'catalog', 'title': '书库', 'subtitle': '你的 Z-Library 书库'},
    <String, dynamic>{'id': 'downloads', 'title': '下载记录', 'subtitle': ''},
  ];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    Map<String, dynamic> book(String title) => <String, dynamic>{
          'title': title,
          'author': '作者',
          'why': '推荐',
          if (llmWhy) 'why_source': 'llm',
        };
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'zlib.status':
        return <String, dynamic>{'ok': true, 'configured': false, 'quota': null};
      case 'zlib.sync_status':
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
      case 'feed.reset':
        resetCalls++;
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        startParams.add(Map<String, dynamic>.from(params));
        if (columns == null) {
          // 老后端：没有 columns 字段，前端退回单栏 feed.next。
          return <String, dynamic>{
            'ok': true,
            'session_id': 's1',
            'phase': 'online',
            'books': <Object?>[
              for (int i = 0; i < 6; i++) book('老后端书$i'),
            ],
            'has_more': true,
          };
        }
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'columns': columns,
          'column': 'today',
          'books': <Object?>[
            for (final String title in (firstColumnBooks ?? const <String>['今日甲', '今日乙']))
              book(title),
          ],
          'cursor': 'today:24',
          'has_more': true,
        };
      case 'feed.column':
        columnParams.add(Map<String, dynamic>.from(params));
        final String id = '${params['column']}';
        if (id == failColumn) {
          return <String, dynamic>{'ok': false, 'error': '这一栏取书失败，稍后重试'};
        }
        final List<List<String>> pages = pageBooks?[id] ?? const <List<String>>[];
        final int index = _page[id] ?? 0;
        _page[id] = index + 1;
        final List<String> batch = index < pages.length ? pages[index] : <String>[];
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'column': id,
          'books': <Object?>[
            for (final String title in batch) book(title),
          ],
          'cursor': '$id:${index + 1}',
          'has_more': index + 1 < pages.length,
          'warming': warming && id == 'douban' && index == 0,
        };
      case 'feed.next':
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'today',
          'books': <Object?>[
            for (int i = 0; i < 6; i++) book('续书$i'),
          ],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

Widget _app(FeedScreen screen) => MaterialApp(home: screen);

/// 逐段往下滑，直到 [text] 出现在屏幕上（离屏栏的 sliver 不 build，
/// 不滑过来就找不到它下面的标题与卡片）。
Future<void> _scrollTo(WidgetTester tester, String text, {int rounds = 14}) async {
  for (int i = 0; i < rounds; i++) {
    if (find.text(text).evaluate().isNotEmpty) return;
    await tester.drag(find.byType(CustomScrollView), const Offset(0, -160));
    await tester.pump(const Duration(milliseconds: 80));
  }
}

void main() {
  testWidgets('六栏标题各自紧贴本栏卡片，栏底有「加载更多」', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: _FakeBridge.sixColumns,
      pageBooks: <String, List<List<String>>>{
        'zrec': <List<String>>[<String>['推荐甲', '推荐乙'], <String>[]],
        'catalog': <List<String>>[<String>['书库甲', '书库乙'], <String>[]],
      },
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 首屏按顺序给栏取第一页：`today` 由 feed.start 带回，其余最多 2 个 feed.column。
    expect(bridge.columnParams.map((Map<String, dynamic> p) => p['column']),
        <String>['zrec', 'douban']);
    expect(bridge.columnParams.first['session_id'], 's1');
    expect(bridge.columnParams.first['cursor'], '');
    // v3.8：栏目改成横向二级类目标签，只显示选中的那一栏。
    for (final String id in <String>['today', 'zrec', 'douban', 'complete', 'catalog', 'downloads']) {
      expect(find.byKey(ValueKey<String>('feed-column-tab-$id')), findsOneWidget);
    }
    // 标签 + 栏标题都写着栏目名。
    expect(find.text('为你推荐'), findsNWidgets(2));
    expect(find.text('今日甲'), findsOneWidget);
    expect(find.text('推荐甲'), findsNothing, reason: '没点标签时不显示别的栏');

    // 点「Z-Library 推荐」标签：切到那一栏（标题行紧贴本栏卡片）。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-zrec')));
    await tester.pumpAndSettle();
    expect(find.text('推荐甲'), findsOneWidget);
    expect(find.text('今日甲'), findsNothing);
    // 标题行带副标题 + 只刷本栏的刷新图标。
    expect(find.text('按书库种子算的新书'), findsOneWidget);
    expect(find.byKey(const Key('feed-column-refresh-zrec')), findsOneWidget);
    // 栏底有显式「加载更多」。
    expect(find.byKey(const Key('feed-column-more-zrec')), findsOneWidget);
    expect(find.text('本栏到底了，下拉可重新开始'), findsNothing);

    // 点「豆瓣榜单」标签：这栏没取到书 → 显示空栏提示，不出卡片也不出标题行。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-douban')));
    await tester.pumpAndSettle();
    expect(find.text('这一栏暂时没有书，下拉可重新开始'), findsOneWidget);
    expect(find.byKey(const Key('feed-column-refresh-douban')), findsNothing);
  });

  testWidgets('滑到底部：只给本栏发 feed.column，带上游标', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': ''},
      ],
      pageBooks: <String, List<List<String>>>{
        // 两页：第一页已取，滑到底自动取第二页。
        'zrec': <List<String>>[
          <String>['甲一', '甲二'],
          <String>['甲三', '甲四'],
        ],
      },
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('甲一'), findsOneWidget);
    // 首屏只取第一页：游标是空的（还没续过）。
    expect(bridge.columnParams.single['cursor'], '');

    // 首屏之外的那一栏滑过来才 build；滑到底触发本栏自动续载。
    await _scrollTo(tester, '加载更多');
    await tester.drag(find.byType(CustomScrollView), const Offset(0, -400));
    await tester.pumpAndSettle();

    // 自动续载只发本栏的请求，并且带着上一页留下的游标。
    final List<Map<String, dynamic>> continuations = bridge.columnParams
        .where((Map<String, dynamic> p) => '${p['cursor']}' != '')
        .toList();
    expect(continuations, isNotEmpty,
        reason: '滑到底必须自动续载');
    for (final Map<String, dynamic> page in continuations) {
      expect(page['column'], 'zrec');
      expect(page['count'], 24);
    }
    expect(continuations.first['cursor'], 'zrec:1');
    expect(find.text('甲三'), findsOneWidget);
    // 两页取完 → 本栏换成「本栏到底了」，不再留「加载更多」。
    await _scrollTo(tester, '本栏到底了，下拉可重新开始');
    expect(find.byKey(const Key('feed-column-more-zrec')), findsNothing);
    expect(find.text('本栏到底了，下拉可重新开始'), findsOneWidget);
  });

  testWidgets('栏底有显式「加载更多」按钮，点它只给本栏发请求', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': ''},
        <String, dynamic>{'id': 'catalog', 'title': '书库', 'subtitle': ''},
      ],
      pageBooks: <String, List<List<String>>>{
        // 只给 zrec 备页；catalog 没有页（空栏，用来验「不串栏」）。
        'zrec': <List<String>>[
          <String>['甲一'],
          <String>['甲三', '甲四'],
        ],
      },
    );
    // 用高一点的视口：短栏的栏底按钮落在首屏内，不用滑就能点。
    await tester.binding.setSurfaceSize(const Size(360, 1400));
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('甲一'), findsOneWidget);

    final int before = bridge.columnParams.length;
    await tester.tap(find.byKey(const Key('feed-column-more-zrec')));
    await tester.pumpAndSettle();

    expect(bridge.columnParams.length, greaterThan(before),
        reason: '点按钮必须真的发请求');
    final Map<String, dynamic> page = bridge.columnParams.last;
    expect(page['column'], 'zrec');
    expect(page['count'], 24);
    expect(page['cursor'], isNot(''),
        reason: '续载要带上游标');
    expect(bridge.columnParams
            .any((Map<String, dynamic> p) => p['column'] == 'catalog' &&
                '${p['cursor']}' == 'zrec:1'),
        isFalse,
        reason: '不能把别的栏当成本栏续载');
    expect(find.text('甲三'), findsOneWidget);
    await tester.binding.setSurfaceSize(null);
  });

  testWidgets('单栏刷新只刷本栏，别的栏卡片不动', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': ''},
        <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': ''},
      ],
      firstColumnBooks: <String>['今日甲', '今日乙'],
      pageBooks: <String, List<List<String>>>{
        'zrec': <List<String>>[<String>['推荐甲'], <String>[]],
      },
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    expect(find.text('今日甲'), findsOneWidget);
    // 点「Z-Library 推荐」标签：切到那一栏。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-zrec')));
    await tester.pumpAndSettle();
    expect(find.text('推荐甲'), findsOneWidget);

    // 切回「为你推荐」，点本栏自己的刷新图标：shuffle:true 只带 column=today。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-today')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const Key('feed-column-refresh-today')));
    await tester.pumpAndSettle();

    final Map<String, dynamic> req = bridge.columnParams.last;
    expect(req['column'], 'today');
    expect(req['shuffle'], isTrue);
    expect(find.text('今日甲'), findsOneWidget);
    // 切回「Z-Library 推荐」栏：它的卡片还在（没被刷今天的请求清掉）。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-zrec')));
    await tester.pumpAndSettle();
    expect(find.text('推荐甲'), findsOneWidget,
        reason: '刷一栏不能把别的栏卡片清掉');
  });

  testWidgets('某栏失败只在栏内显示中文报错，别的栏照常', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': ''},
        <String, dynamic>{'id': 'zrec', 'title': 'Z-Library 推荐', 'subtitle': ''},
      ],
      failColumn: 'zrec',
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 点「Z-Library 推荐」标签：这栏失败 → 栏内显示中文报错。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-zrec')));
    await tester.pumpAndSettle();
    expect(find.text('这一栏取书失败，稍后重试'), findsOneWidget);
    // 别的栏不受影响：切回「为你推荐」卡片还在。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-today')));
    await tester.pumpAndSettle();
    expect(find.text('今日甲'), findsOneWidget);
    expect(find.text('加载更多'), findsOneWidget);
  });

  testWidgets('空栏隐藏：没有卡片的栏不显示标题行', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': ''},
        <String, dynamic>{'id': 'douban', 'title': '豆瓣榜单', 'subtitle': ''},
        <String, dynamic>{'id': 'downloads', 'title': '下载记录', 'subtitle': ''},
      ],
      pageBooks: <String, List<List<String>>>{
        'douban': <List<String>>[<String>[]],
        'downloads': <List<String>>[<String>[]],
      },
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('今日甲'), findsOneWidget);
    // 取不到书的栏：标签还在，但切过去只显示空栏提示（标题、副标题、加载更多都不显示）。
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-douban')));
    await tester.pumpAndSettle();
    expect(find.text('这一栏暂时没有书，下拉可重新开始'), findsOneWidget);
    expect(find.byKey(const Key('feed-column-refresh-douban')), findsNothing);
    await tester.tap(find.byKey(const ValueKey<String>('feed-column-tab-downloads')));
    await tester.pumpAndSettle();
    expect(find.text('这一栏暂时没有书，下拉可重新开始'), findsOneWidget);
    expect(find.byKey(const Key('feed-column-refresh-downloads')), findsNothing);
  });

  testWidgets('某栏 warming：栏内显示「正在准备本栏数据」，不显示报错',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'douban', 'title': '豆瓣榜单', 'subtitle': ''},
      ],
      warming: true,
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 豆瓣池还在后台冷启动：栏内给等待提示，不是空白也不是报错。
    await _scrollTo(tester, '正在准备本栏数据，稍后自动重试…');
    expect(find.text('正在准备本栏数据，稍后自动重试…'), findsOneWidget);
    expect(find.textContaining('加载失败'), findsNothing);
  });

  testWidgets('老后端没有 columns：退回单栏瀑布流，仍能用 feed.next 续载',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 没有栏目标题行，也没有「加载更多」按钮 —— 还是原来的无限滚动。
    expect(find.text('老后端书0'), findsOneWidget);
    expect(find.byKey(const Key('feed-column-more-zrec')), findsNothing);
    expect(find.text('加载更多'), findsNothing);
    expect(bridge.columnParams.isEmpty, isTrue);

    for (int i = 0; i < 20; i++) {
      await tester.drag(find.byType(CustomScrollView), const Offset(0, -400));
      await tester.pump(const Duration(milliseconds: 60));
    }
    await tester.pump(const Duration(milliseconds: 200));
    expect(bridge.calls.where((String m) => m == 'feed.next').length,
        greaterThanOrEqualTo(1),
        reason: '老后端路径要能自动续载');
  });

  testWidgets('推荐理由是大模型补写时，卡片显示「AI 补充」小标记',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': ''},
      ],
      firstColumnBooks: <String>['今日甲'],
    );
    // 引擎在书单里标 why_source=llm。
    bridge.llmWhy = true;
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('今日甲'), findsOneWidget);
    expect(find.text('AI 补充'), findsOneWidget);
    final FeedCard card = tester.widget<FeedCard>(find.byType(FeedCard));
    expect(card.whySource, 'llm');
  });

  testWidgets('推荐理由是模板文案时不显示标记', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      columns: <Map<String, dynamic>>[
        <String, dynamic>{'id': 'today', 'title': '为你推荐', 'subtitle': ''},
      ],
      firstColumnBooks: <String>['今日甲'],
    );
    await tester.pumpWidget(_app(FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('今日甲'), findsOneWidget);
    expect(find.text('AI 补充'), findsNothing);
  });
}