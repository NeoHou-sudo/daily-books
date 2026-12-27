import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:daily_books/widgets/download_wait.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：推荐流为空（走空态），搜索与下载按脚本走。
class _FakeBridge extends NativeBridge {
  _FakeBridge({
    this.cards = const <Map<String, dynamic>>[],
    this.loggedIn = true,
  }) {
    available = true;
  }

  final List<Map<String, dynamic>> cards;
  final List<Map<String, dynamic>> searchParams = <Map<String, dynamic>>[];
  final List<Map<String, dynamic>> downloadRuns = <Map<String, dynamic>>[];
  int statusCalls = 0;
  bool loggedIn = true;
  bool alwaysRunning = false;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'zlib.status':
        return <String, dynamic>{
          'ok': true,
          'configured': loggedIn,
          'quota': loggedIn ? <String, dynamic>{'remaining': 3} : null,
        };
      case 'zlib.sync_status':
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'online',
          'books': <Object?>[],
          'has_more': false,
        };
      case 'zlib.search':
        searchParams.add(Map<String, dynamic>.from(params));
        return <String, dynamic>{
          'ok': true,
          'keyword': params['keyword'],
          'cards': cards,
          'hidden': 2,
        };
      case 'download.run':
        downloadRuns.add(Map<String, dynamic>.from(params));
        return <String, dynamic>{'ok': true, 'job_id': 'j1'};
      case 'download.status':
        statusCalls++;
        final bool done = alwaysRunning ? false : statusCalls >= 2;
        return <String, dynamic>{
          'ok': true,
          'state': done ? 'done' : 'running',
          'results': done
              ? <Object?>[
                  <String, dynamic>{
                    'ok': true,
                    'file': '/data/books/甲.epub',
                    'ext': 'epub',
                  },
                ]
              : <Object?>[],
        };
      case 'bookshelf.add':
        return <String, dynamic>{'ok': true};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  testWidgets('未登录：搜索框仍在，提交提示先登录', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(loggedIn: false);
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    // 未登录时额度条不显示，但搜索框还在。
    expect(find.text('搜索书名 / 作者'), findsOneWidget);
    expect(find.byKey(const Key('feed-search-submit')), findsOneWidget);
    expect(find.text('今天还剩'), findsNothing);

    // 点搜索 → 提示先登录，且没调 zlib.search。
    await tester.enterText(find.byKey(const Key('feed-search-field')), '甲');
    await tester.tap(find.byKey(const Key('feed-search-submit')));
    await tester.pumpAndSettle();
    expect(bridge.searchParams.isEmpty, isTrue);
    expect(find.textContaining('请先登录 Z-Library'), findsOneWidget);
  });

  testWidgets('搜索结果面板：书名/作者/评分/格式，每条带下载按钮',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(cards: <Map<String, dynamic>>[
      <String, dynamic>{
        'title': '甲',
        'author': '作者甲',
        'rating': 4.2,
        'extension': 'epub',
      },
      <String, dynamic>{'title': '乙', 'author': '作者乙', 'extension': 'pdf'},
    ]);
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    await tester.enterText(find.byKey(const Key('feed-search-field')), '甲');
    await tester.tap(find.byKey(const Key('feed-search-submit')));
    await tester.pumpAndSettle();

    expect(bridge.searchParams.single['keyword'], '甲');
    expect(find.textContaining('搜索结果（2）'), findsOneWidget);
    // 书名 / 作者 / 评分 / 格式都在（书名在搜索框与结果里各出现一次）。
    expect(find.byKey(const Key('feed-search-card-0')), findsOneWidget);
    expect(find.textContaining('作者甲'), findsOneWidget);
    expect(find.textContaining('评分 4.2'), findsOneWidget);
    expect(find.textContaining('EPUB'), findsOneWidget);
    // 被过滤数量。
    expect(find.textContaining('已隐藏 2 本'), findsOneWidget);
    // 每条一个下载按钮。
    expect(find.byKey(const Key('feed-search-download-0')), findsOneWidget);
    expect(find.byKey(const Key('feed-search-download-1')), findsOneWidget);
  });

  testWidgets('点下载：download.run → 轮询 status → 加入书架并提示',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(cards: <Map<String, dynamic>>[
      <String, dynamic>{
        'title': '甲',
        'author': '作者甲',
        'extension': 'epub',
      },
    ]);
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await tester.enterText(find.byKey(const Key('feed-search-field')), '甲');
    await tester.tap(find.byKey(const Key('feed-search-submit')));
    await tester.pumpAndSettle();

    await tester.tap(find.byKey(const Key('feed-search-download-0')));
    await tester.pumpAndSettle();

    expect(bridge.downloadRuns.length, 1);
    expect(bridge.downloadRuns.single['titles'], <String>['甲']);
    expect(bridge.statusCalls, greaterThanOrEqualTo(2));
    expect(find.textContaining('已下载并加入书架：甲'), findsOneWidget);
    // 下载完从结果列表里移除。
    expect(find.byKey(const Key('feed-search-download-0')), findsNothing);
  });

  test('waitDownload：成功 / 失败 / 超时三种口径', () async {
    final _FakeBridge ok = _FakeBridge();
    final DownloadPoll done = await waitDownload(
      ok,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 10),
    );
    expect(done.state, 'done');
    expect(done.ok, isTrue);
    expect(done.result!['file'], '/data/books/甲.epub');

    // 超时：用只回 running 的桥（statusCalls 始终 < 2）。
    final _FakeBridge hang = _FakeBridge();
    hang.alwaysRunning = true;
    final DownloadPoll timeout = await waitDownload(
      hang,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 5),
      timeout: const Duration(milliseconds: 40),
    );
    expect(timeout.state, 'timeout');
    expect(timeout.ok, isFalse);

    // 取消：不再轮询。
    final DownloadPoll cancelled = await waitDownload(
      hang,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 5),
      isCancelled: () => true,
    );
    expect(cancelled.state, 'cancelled');
  });
}