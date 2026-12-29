import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/book_detail_screen.dart';
import 'package:daily_books/screens/bookshelf_screen.dart';
import 'package:daily_books/theme/app_prefs.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// v3.11 AC1：书架里没文件没书源的书。
///
/// - 点开不再只弹「没有可打开的本地文件或书源」，而是弹对话框（去搜书 / 去详情页下载）；
/// - 「去搜书」把书名交给 `onFindBook`；
/// - 「去详情页下载」进 `BookDetailScreen` 且标题正确；
/// - 正在下载 / 排队中点开 → snack 带「排队第」；
/// - 仿真书架格与列表卡片显示下载状态（下载中 / 排队第 N / 待下载）。
///
/// 默认画布是手机尺寸（360×800dp），避免横屏画布让书架格子溢出。

void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

class _ShelfBridge extends NativeBridge {
  _ShelfBridge({
    this.items = const <Map<String, dynamic>>[],
    this.queue = const <String, dynamic>{'ok': true, 'running': <Object?>[], 'queued': <Object?>[], 'recent': <Object?>[]},
  }) {
    available = true;
  }

  final List<Map<String, dynamic>> items;
  final Map<String, dynamic> queue;
  int queueCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{
          'ok': true,
          'items': items,
          'total': items.length,
        };
      case 'bookshelf.groups':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'stats.lifetime':
        return <String, dynamic>{'ok': true};
      case 'download.queue':
        queueCalls++;
        return queue;
      case 'zlib.status':
        return <String, dynamic>{
          'ok': true,
          'configured': true,
          'quota': <String, dynamic>{'used': 1, 'limit': 10, 'remaining': 5},
        };
      case 'zlib.quota':
        return <String, dynamic>{'ok': false, 'error': '没网'};
      case 'books.related':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'books.detail':
        return <String, dynamic>{'ok': false};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 一本没文件没书源的书（AC1 的目标书）。
Map<String, dynamic> _noSource({
  int id = 1,
  String title = '《地煞七十二变》',
  String author = '合阳祭酒',
}) {
  return <String, dynamic>{
    'id': id,
    'title': title,
    'author': author,
    'format': 'epub',
    'status': 'want',
    'group_name': '默认',
    'starred': false,
    'progress': 0,
    'total_chapters': 0,
    'category': '玄幻',
    'file_path': '',
    'source_id': '',
    'source_url': '',
  };
}

/// 一本有本地文件的书（不应显示「待下载」pill）。
Map<String, dynamic> _localBook({int id = 2, String title = '《茶馆》'}) {
  return <String, dynamic>{
    'id': id,
    'title': title,
    'author': '老舍',
    'format': 'epub',
    'status': 'want',
    'group_name': '默认',
    'starred': false,
    'progress': 0.3,
    'total_chapters': 0,
    'category': '文学',
    'file_path': '/data/books/茶馆.epub',
    'source_id': '',
    'source_url': '',
  };
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('没文件没书源点开 → 弹对话框（不再只弹一句提示）',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[_noSource()],
    );
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    await tester.tap(find.text('《地煞七十二变》').first, warnIfMissed: false);
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();

    expect(find.text('《地煞七十二变》还没下载到本地'), findsOneWidget);
    expect(find.textContaining('它加入了书架，但当时没下载'), findsOneWidget);
    expect(find.text('去搜书'), findsOneWidget);
    expect(find.text('去详情页下载'), findsOneWidget);
    expect(find.text('这本书没有可打开的本地文件或书源'), findsNothing);
  });

  testWidgets('点「去搜书」→ onFindBook 收到书名', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[_noSource()],
    );
    String? found;
    await tester.pumpWidget(MaterialApp(
      home: BookshelfScreen(
        bridge: bridge,
        onFindBook: (String title) => found = title,
      ),
    ));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    await tester.tap(find.text('《地煞七十二变》').first, warnIfMissed: false);
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();
    await tester.tap(find.text('去搜书'));
    await tester.pumpAndSettle();

    expect(found, '《地煞七十二变》');
  });

  testWidgets('点「去详情页下载」→ 进入 BookDetailScreen 且标题正确',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[_noSource()],
    );
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    await tester.tap(find.text('《地煞七十二变》').first, warnIfMissed: false);
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();
    await tester.tap(find.text('去详情页下载'));
    await tester.pumpAndSettle();

    expect(find.byType(BookDetailScreen), findsOneWidget);
    expect(find.text('《地煞七十二变》'), findsWidgets);
    expect(find.text('从 Z-Library 下载'), findsOneWidget);
  });

  testWidgets('排队中点开 → snack 带「排队第」', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[_noSource()],
      queue: <String, dynamic>{
        'ok': true,
        'running': <Object?>[],
        'queued': <Map<String, dynamic>>[
          <String, dynamic>{
            'job_id': 'j1',
            'titles': <String>['《地煞七十二变》'],
            'state': 'queued',
            'position': 2,
            'done': 0,
            'total': 1,
            'ok_count': 0,
            'progress': 0,
            'error': '',
            'created_at': 100,
          },
        ],
        'recent': <Object?>[],
      },
    );
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    await tester.tap(find.text('《地煞七十二变》').first, warnIfMissed: false);
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();

    expect(
      find.text('《地煞七十二变》正在下载中（排队第 2 位），下载好就能打开'),
      findsOneWidget,
    );
  });

  testWidgets('仿真书架格：没文件没书源显示下载状态（下载中 / 待下载），有文件的不显示',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[
        _noSource(id: 1, title: '《下载中的书》'),
        _noSource(id: 2, title: '《没任务的书》'),
        _localBook(),
      ],
      queue: <String, dynamic>{
        'ok': true,
        'running': <Map<String, dynamic>>[
          <String, dynamic>{
            'job_id': 'j1',
            'titles': <String>['《下载中的书》'],
            'state': 'running',
            'position': 0,
            'done': 1,
            'total': 2,
            'ok_count': 0,
            'progress': 0.5,
            'error': '',
            'created_at': 100,
          },
        ],
        'queued': <Object?>[],
        'recent': <Object?>[],
      },
    );
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    // 下载中：封面左上角有「下载中 50%」pill。
    expect(find.text('下载中 50%'), findsOneWidget);
    // 没任务：显示「待下载」。
    expect(find.text('待下载'), findsOneWidget);
    // 有本地文件的书：不显示「待下载」。
    expect(find.text('待下载'), findsOneWidget);
    expect(bridge.queueCalls, greaterThan(0));
  });

  testWidgets('列表卡片：没文件没书源的书有「待下载」pill',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    SharedPreferences.setMockInitialValues(<String, Object>{});
    final AppPrefs prefs = await AppPrefs.load();
    await prefs.setShelfView('list');
    final _ShelfBridge bridge = _ShelfBridge(
      items: <Map<String, dynamic>>[_noSource(title: '《列表里的书》')],
    );
    await tester.pumpWidget(MaterialApp(
      home: AppPrefsScope(
        prefs: prefs,
        child: BookshelfScreen(bridge: bridge),
      ),
    ));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    // 列表视图下，没文件没书源的书显示「待下载」pill。
    expect(find.text('《列表里的书》'), findsOneWidget);
    expect(find.text('待下载'), findsOneWidget);
  });
}
