import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/book_detail_screen.dart';
import 'package:daily_books/screens/zlib_screen.dart';
import 'package:daily_books/widgets/download_notification.dart';
import 'package:daily_books/widgets/download_wait.dart';
import 'package:daily_books/widgets/feed_card.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// 一次 running 的 `download.status` 返回。
Map<String, dynamic> _running({
  int done = 0,
  int total = 0,
  String current = '',
}) {
  return <String, dynamic>{
    'ok': true,
    'state': 'running',
    'progress': total > 0 ? done / total : 0,
    'current': current,
    'done': done,
    'total': total,
    'results': <Object?>[],
    'ok_count': 0,
    'quota_remaining': null,
    'error': '',
  };
}

/// 一次 done 的 `download.status` 返回。
Map<String, dynamic> _done(
  List<Map<String, dynamic>> results, {
  int? quotaRemaining,
  int? okCount,
  String error = '',
}) {
  return <String, dynamic>{
    'ok': true,
    'state': 'done',
    'progress': 1.0,
    'current': '',
    'done': results.length,
    'total': results.length,
    'results': results,
    'ok_count': okCount ??
        results.where((Map<String, dynamic> r) => r['ok'] == true).length,
    'quota_remaining': quotaRemaining,
    'error': error,
  };
}

/// 按脚本回 `download.status` 的假引擎（脚本用完就重复最后一条）。
class _ScriptBridge extends NativeBridge {
  _ScriptBridge(this.responses) {
    available = true;
  }

  final List<Map<String, dynamic>> responses;
  int calls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    if (method == 'download.status') {
      final int index = calls < responses.length ? calls : responses.length - 1;
      calls++;
      return responses[index];
    }
    return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
  }
}

/// 推荐卡片用的假引擎：`bookshelf.add` 带不带 `job_id`、下载成不成功可配。
class _ShelfBridge extends NativeBridge {
  _ShelfBridge({
    this.jobId = 'j1',
    this.downloadError = '',
    this.status = const <Map<String, dynamic>>[],
  }) {
    available = true;
  }

  final String jobId;

  /// v3.11 AC2：`bookshelf.add` 排队失败时回传的 `download_error`（没有 `job_id`）。
  final String downloadError;
  final List<Map<String, dynamic>> status;
  final List<Map<String, dynamic>> shelfAdds = <Map<String, dynamic>>[];
  int statusCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.add':
        shelfAdds.add(Map<String, dynamic>.from(params));
        if (jobId.isEmpty) {
          if (downloadError.isNotEmpty) {
            return <String, dynamic>{'ok': true, 'download_error': downloadError};
          }
          return <String, dynamic>{'ok': true};
        }
        return <String, dynamic>{'ok': true, 'job_id': jobId};
      case 'download.status':
        final int index =
            statusCalls < status.length ? statusCalls : status.length - 1;
        statusCalls++;
        return status[index];
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// Z-Library 页用的假引擎。
class _ZlibBridge extends NativeBridge {
  _ZlibBridge() {
    available = true;
  }

  final List<String> calls = <String>[];
  final List<Map<String, dynamic>> downloadRuns = <Map<String, dynamic>>[];
  int statusCalls = 0;
  int quotaCalls = 0;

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
          'configured': true,
          'email': 'a@b.c',
          'address': 'https://z.example',
          'address_source': 'config',
          'quota': <String, dynamic>{'used': 1, 'limit': 10, 'remaining': 9},
        };
      case 'zlib.quota':
        quotaCalls++;
        return <String, dynamic>{
          'ok': true,
          'used': 3,
          'limit': 10,
          'remaining': 7,
        };
      case 'settings.get':
        return <String, dynamic>{
          'ok': true,
          'settings': <String, dynamic>{},
        };
      case 'zlib.search':
        return <String, dynamic>{
          'ok': true,
          'cards': <Map<String, dynamic>>[
            <String, dynamic>{
              'title': '甲',
              'author': '作者甲',
              'cover': 'https://cdn-zlib.example/c/1.jpg',
              'extension': 'epub',
            },
            <String, dynamic>{
              'title': '乙',
              'author': '作者乙',
              'extension': 'pdf',
            },
          ],
        };
      case 'download.run':
        downloadRuns.add(Map<String, dynamic>.from(params));
        return <String, dynamic>{'ok': true, 'job_id': 'j1', 'queued': 2};
      case 'download.status':
        statusCalls++;
        if (statusCalls <= 1) {
          return _running(done: 0, total: 2, current: '甲');
        }
        return _done(<Map<String, dynamic>>[
          <String, dynamic>{'ok': true, 'title': '甲'},
          <String, dynamic>{'ok': true, 'title': '乙'},
        ], quotaRemaining: 7);
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 书籍详情页用的假引擎。
class _DetailBridge extends NativeBridge {
  _DetailBridge({
    this.status = const <Map<String, dynamic>>[],
    this.jobId = 'j1',
    this.downloadError = '',
  }) {
    available = true;
  }

  final List<Map<String, dynamic>> status;

  /// v3.11 AC2：`bookshelf.add` 排队失败时回传的 `download_error`（没有 `job_id`）。
  final String jobId;
  final String downloadError;
  final List<Map<String, dynamic>> shelfAdds = <Map<String, dynamic>>[];
  int statusCalls = 0;
  int zlibStatusCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'zlib.status':
        zlibStatusCalls++;
        return <String, dynamic>{
          'ok': true,
          'configured': true,
          'quota': <String, dynamic>{'used': 1, 'limit': 10, 'remaining': 5},
        };
      case 'bookshelf.add':
        shelfAdds.add(Map<String, dynamic>.from(params));
        if (jobId.isEmpty) {
          if (downloadError.isNotEmpty) {
            return <String, dynamic>{'ok': true, 'download_error': downloadError};
          }
          return <String, dynamic>{'ok': true};
        }
        return <String, dynamic>{'ok': true, 'job_id': jobId};
      case 'download.status':
        final int index =
            statusCalls < status.length ? statusCalls : status.length - 1;
        statusCalls++;
        return status[index];
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('waitDownload：done+ok 成功 / done+ok=false 失败 / failed 带原因', () async {
    final _ScriptBridge ok = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 0, total: 1),
      _done(<Map<String, dynamic>>[
        <String, dynamic>{
          'ok': true,
          'title': '甲',
          'file': '/data/books/甲.epub',
          'ext': 'epub',
        },
      ], quotaRemaining: 4),
    ]);
    final DownloadPoll done = await waitDownload(
      ok,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
    );
    expect(done.state, 'done');
    expect(done.ok, isTrue);
    expect(done.result!['file'], '/data/books/甲.epub');
    expect(done.okCount, 1);
    expect(done.quotaRemaining, 4);
    expect(done.progress, 1);
    expect(done.done, 1);
    expect(done.total, 1);

    // state 是 done 但 results[0].ok=false：算失败，并带上原因。
    final _ScriptBridge partial = _ScriptBridge(<Map<String, dynamic>>[
      _done(<Map<String, dynamic>>[
        <String, dynamic>{'ok': false, 'title': '甲', 'error': '没有可下载的版本'},
      ]),
    ]);
    final DownloadPoll failed = await waitDownload(
      partial,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
    );
    expect(failed.state, 'failed');
    expect(failed.ok, isFalse);
    expect(failed.error, '没有可下载的版本');

    // 全失败：state == failed，原因取单本的具体错误。
    final _ScriptBridge allFail = _ScriptBridge(<Map<String, dynamic>>[
      <String, dynamic>{
        'ok': true,
        'state': 'failed',
        'done': 1,
        'total': 1,
        'ok_count': 0,
        'results': <Map<String, dynamic>>[
          <String, dynamic>{'ok': false, 'title': '甲', 'error': '网络错误'},
        ],
        'error': '下载失败，请检查网络或稍后重试',
      },
    ]);
    final DownloadPoll allFailed = await waitDownload(
      allFail,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
    );
    expect(allFailed.state, 'failed');
    expect(allFailed.ok, isFalse);
    expect(allFailed.error, '网络错误');

    // 超时：一直 running。
    final _ScriptBridge hang = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 0, total: 1),
    ]);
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

  test('waitDownload：onTick 带进度（第 X / Y 本），没有 total 退回已用秒数', () async {
    final _ScriptBridge progress = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 0, total: 3),
      _running(done: 1, total: 3),
      _running(done: 2, total: 3),
      _done(<Map<String, dynamic>>[
        <String, dynamic>{'ok': true, 'title': '甲'},
      ]),
    ]);
    final List<String> messages = <String>[];
    final DownloadPoll poll = await waitDownload(
      progress,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
      onTick: messages.add,
    );
    expect(poll.state, 'done');
    expect(messages, <String>[
      '正在下载《甲》…（第 1 / 3 本）',
      '正在下载《甲》…（第 2 / 3 本）',
      '正在下载《甲》…（第 3 / 3 本）',
    ]);

    final _ScriptBridge noTotal = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 0, total: 0),
      _done(<Map<String, dynamic>>[
        <String, dynamic>{'ok': true, 'title': '甲'},
      ]),
    ]);
    final List<String> old = <String>[];
    await waitDownload(
      noTotal,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
      onTick: old.add,
    );
    expect(old.single, matches(RegExp(r'^正在下载《甲》…（已用 \d+ 秒）$')));
  });

  test('waitDownloadJob：进度快照字段（done / total / current / ok_count / quota_remaining）',
      () async {
    final _ScriptBridge bridge = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 1, total: 2, current: '乙'),
      _done(<Map<String, dynamic>>[
        <String, dynamic>{'ok': true, 'title': '甲'},
        <String, dynamic>{'ok': false, 'title': '乙', 'error': '失败'},
      ], quotaRemaining: 7, okCount: 1),
    ]);
    final List<DownloadJobStatus> ticks = <DownloadJobStatus>[];
    final DownloadJobStatus job = await waitDownloadJob(
      bridge,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
      onTick: (DownloadJobStatus status, String _) => ticks.add(status),
    );
    expect(ticks.single.done, 1);
    expect(ticks.single.total, 2);
    expect(ticks.single.current, '乙');
    expect(job.state, 'done');
    expect(job.finished, isTrue);
    expect(job.results.length, 2);
    expect(job.okCount, 1);
    expect(job.quotaRemaining, 7);
  });

  test('通知栏：安卓上轮询时 show / update / hide；没有通道时静默跳过', () async {
    const MethodChannel channel = MethodChannel('dailybooks/download');
    final List<MethodCall> calls = <MethodCall>[];
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (MethodCall call) async {
      calls.add(call);
      return true;
    });
    DownloadNotification.debugAndroid = true;
    addTearDown(() {
      DownloadNotification.debugAndroid = null;
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null);
    });

    final _ScriptBridge bridge = _ScriptBridge(<Map<String, dynamic>>[
      _running(done: 0, total: 2),
      _done(<Map<String, dynamic>>[
        <String, dynamic>{'ok': true, 'title': '甲'},
        <String, dynamic>{'ok': true, 'title': '乙'},
      ]),
    ]);
    final DownloadJobStatus job = await waitDownloadJob(
      bridge,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
    );
    expect(job.state, 'done');
    expect(
      calls.map((MethodCall c) => c.method).toList(),
      <String>['show', 'update', 'hide'],
    );
    final Map<Object?, Object?> updateArgs =
        (calls[1].arguments as Map<Object?, Object?>);
    expect(updateArgs['text'], '正在下载《甲》· 第 1 / 2 本');

    // 通道缺失：不抛异常。
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
    await DownloadNotification.show('每日书单', '正在下载《甲》');
    await DownloadNotification.update('每日书单', '正在下载《甲》· 第 1 / 2 本');
    await DownloadNotification.hide();

    // 非安卓（桌面端 / 测试环境）：不调通道、不报错。
    DownloadNotification.debugAndroid = false;
    final int before = calls.length;
    await DownloadNotification.show('每日书单', '正在下载《甲》');
    await DownloadNotification.update('每日书单', '正在下载《甲》· 第 1 / 2 本');
    await DownloadNotification.hide();
    expect(calls.length, before);
  });

  testWidgets('推荐卡片加入书架：bookshelf.add{download:true} 拿到 job_id 后后台轮询，成功才提示成功',
      (WidgetTester tester) async {
    final _ShelfBridge bridge = _ShelfBridge(
      status: <Map<String, dynamic>>[
        _done(<Map<String, dynamic>>[
          <String, dynamic>{'ok': true, 'title': '甲'},
        ]),
      ],
    );
    int downloaded = 0;
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox(
            width: 170,
            child: FeedCard(
              title: '甲',
              author: '作者甲',
              aspect: 2 / 3,
              bridge: bridge,
              onDownloaded: () => downloaded++,
            ),
          ),
        ),
      ),
    ));

    await tester.tap(find.byIcon(Icons.add_shopping_cart_outlined));
    await tester.pump();
    await tester.pump();
    expect(bridge.shelfAdds.single['download'], isTrue);
    // 不阻塞界面：立刻提示已在后台下载。
    expect(find.text('已加入书架，正在后台下载…'), findsOneWidget);

    await tester.pumpAndSettle();
    // 第一条提示 4 秒后消失，第二条「已下载并加入书架」接着显示。
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(find.text('已下载并加入书架：《甲》'), findsOneWidget);
    expect(find.textContaining('下载失败'), findsNothing);
    expect(downloaded, 1);
  });

  testWidgets('推荐卡片加入书架：下载失败提示中文原因，不提示成功',
      (WidgetTester tester) async {
    final _ShelfBridge bridge = _ShelfBridge(
      status: <Map<String, dynamic>>[
        _done(<Map<String, dynamic>>[
          <String, dynamic>{'ok': false, 'title': '甲', 'error': '没有可下载的版本'},
        ]),
      ],
    );
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox(
            width: 170,
            child: FeedCard(title: '甲', aspect: 2 / 3, bridge: bridge),
          ),
        ),
      ),
    ));

    await tester.tap(find.byIcon(Icons.add_shopping_cart_outlined));
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();
    await tester.pump(const Duration(seconds: 5));
    await tester.pumpAndSettle();
    expect(find.text('《甲》下载失败：没有可下载的版本'), findsOneWidget);
    expect(find.textContaining('已下载并加入书架'), findsNothing);
  });

  testWidgets('推荐卡片加入书架：没拿到 job_id（额度用尽 / 未配置）照常提示已加入书架',
      (WidgetTester tester) async {
    final _ShelfBridge bridge = _ShelfBridge(jobId: '');
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox(
            width: 170,
            child: FeedCard(title: '甲', aspect: 2 / 3, bridge: bridge),
          ),
        ),
      ),
    ));

    await tester.tap(find.byIcon(Icons.add_shopping_cart_outlined));
    await tester.pump();
    await tester.pump();
    expect(bridge.shelfAdds.single['download'], isTrue);
    expect(find.text('已加入书架：甲'), findsOneWidget);
    expect(bridge.statusCalls, 0);
  });

  testWidgets('推荐卡片加入书架：没排上队且引擎回传 download_error 时，提示里写出原因',
      (WidgetTester tester) async {
    // v3.11 AC2：额度用尽等排队失败，`bookshelf.add` 回 `download_error`（没有 job_id）。
    final _ShelfBridge bridge = _ShelfBridge(
      jobId: '',
      downloadError: '今日下载额度已用完，明天再试',
    );
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Center(
          child: SizedBox(
            width: 170,
            child: FeedCard(title: '甲', aspect: 2 / 3, bridge: bridge),
          ),
        ),
      ),
    ));

    await tester.tap(find.byIcon(Icons.add_shopping_cart_outlined));
    await tester.pump();
    await tester.pump();
    expect(find.text('已加入书架，但没开始下载：今日下载额度已用完，明天再试'), findsOneWidget);
    expect(find.text('已加入书架：甲'), findsNothing);
    expect(bridge.statusCalls, 0);
  });

  testWidgets('详情页下载：bookshelf.add{download:true} → 轮询 → 成功提示并刷新额度',
      (WidgetTester tester) async {
    final _DetailBridge bridge = _DetailBridge(
      status: <Map<String, dynamic>>[
        _done(<Map<String, dynamic>>[
          <String, dynamic>{
            'ok': true,
            'title': '甲',
            'file': '/data/books/甲.epub',
            'ext': 'epub',
          },
        ]),
      ],
    );
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(
          title: '甲',
          author: '作者甲',
          category: '小说',
          cover: 'https://cdn-zlib.example/c/1.jpg',
        ),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();

    await tester.dragUntilVisible(
      find.text('从 Z-Library 下载'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    expect(find.text('今天还剩 5 本'), findsOneWidget);
    final int zlibBefore = bridge.zlibStatusCalls;
    await tester.tap(find.text('从 Z-Library 下载'));
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();

    final Map<String, dynamic> added = bridge.shelfAdds.single;
    expect(added['download'], isTrue);
    expect(added['cover'], 'https://cdn-zlib.example/c/1.jpg');
    expect(added['author'], '作者甲');
    expect(find.textContaining('已下载并加入书架：/data/books/甲.epub'), findsOneWidget);
    // 下载完成后重新读了一次额度（AC7）。
    expect(bridge.zlibStatusCalls, greaterThan(zlibBefore));
    expect(find.text('今天还剩 5 本'), findsOneWidget);
  });

  testWidgets('详情页下载：results[0].ok=false → 提示失败原因，不显示成功',
      (WidgetTester tester) async {
    final _DetailBridge bridge = _DetailBridge(
      status: <Map<String, dynamic>>[
        _done(<Map<String, dynamic>>[
          <String, dynamic>{'ok': false, 'title': '甲', 'error': '没有可下载的版本'},
        ]),
      ],
    );
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(title: '甲', author: '作者甲'),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.text('从 Z-Library 下载'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('从 Z-Library 下载'));
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();

    // 页面上的失败文案 + 提示条都带原因。
    expect(find.text('下载失败：没有可下载的版本'), findsWidgets);
    expect(find.textContaining('已下载并加入书架'), findsNothing);
  });

  testWidgets('详情页下载：没排上队且引擎回传 download_error 时，提示里写出原因',
      (WidgetTester tester) async {
    // v3.11 AC2：额度用尽等排队失败，`bookshelf.add` 回 `download_error`（没有 job_id）。
    final _DetailBridge bridge = _DetailBridge(
      jobId: '',
      downloadError: '今日下载额度已用完，明天再试',
    );
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(title: '甲', author: '作者甲'),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.text('从 Z-Library 下载'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('从 Z-Library 下载'));
    await tester.pump();
    await tester.pump();
    await tester.pumpAndSettle();

    // 页面上的提示与提示条都带具体原因，不再只说「已加入书架」。
    expect(find.text('已加入书架，但没开始下载：今日下载额度已用完，明天再试'), findsWidgets);
    expect(find.text('已加入书架'), findsNothing);
    expect(find.textContaining('已下载并加入书架'), findsNothing);
  });

  testWidgets('Z-Library 下载：items 带封面/作者/格式，显示进度并在完成后刷新额度',
      (WidgetTester tester) async {
    final _ZlibBridge bridge = _ZlibBridge();
    await tester.pumpWidget(MaterialApp(home: ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    final int quotaBefore = bridge.quotaCalls;

    final Finder keywordField = find.byWidgetPredicate((Widget w) =>
        w is TextField && w.decoration?.hintText == '输入书名 / 作者关键词');
    await tester.dragUntilVisible(
      keywordField,
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.enterText(keywordField, '甲');
    await tester.tap(find.widgetWithText(OutlinedButton, '搜索'));
    await tester.pumpAndSettle();

    await tester.dragUntilVisible(
      find.text('下载所选'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byType(Checkbox).first);
    await tester.pumpAndSettle();
    await tester.tap(find.text('下载所选'));
    await tester.pump();
    await tester.pump();

    // 轮询运行中：页面上有进度行。
    expect(find.text('正在下载《甲》· 第 1 / 2 本'), findsOneWidget);

    await tester.pump(const Duration(milliseconds: 800));
    await tester.pumpAndSettle();

    expect(bridge.downloadRuns.length, 1);
    final Map<String, dynamic> run = bridge.downloadRuns.single;
    expect(run['auto_shelve'], isTrue);
    expect(run['items'], <Map<String, dynamic>>[
      <String, dynamic>{
        'title': '甲',
        'author': '作者甲',
        'cover': 'https://cdn-zlib.example/c/1.jpg',
        'format': 'epub',
      },
    ]);
    // 下载完成后重新读了额度：已用 / 剩余 跟着变。
    expect(bridge.quotaCalls, greaterThan(quotaBefore));
    await tester.drag(find.byType(ListView), const Offset(0, 2000));
    await tester.pumpAndSettle();
    expect(find.textContaining('已用 3 / 10 · 剩余 7'), findsOneWidget);
  });

  test('waitDownload：引擎原因自带的「下载失败：」前缀不重复出现', () async {
    final _ScriptBridge prefixed = _ScriptBridge(<Map<String, dynamic>>[
      _done(<Map<String, dynamic>>[
        <String, dynamic>{
          'ok': false,
          'title': '甲',
          'error': '下载失败：打开详情页失败（HTTP 517）',
        },
      ]),
    ]);
    final DownloadPoll poll = await waitDownload(
      prefixed,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
    );
    expect(poll.state, 'failed');
    expect(poll.error, '打开详情页失败（HTTP 517）');
    expect(poll.error!.startsWith('下载失败'), isFalse);
  });
}
