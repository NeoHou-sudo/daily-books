import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/zlib_screen.dart';
import 'package:daily_books/widgets/download_queue_sheet.dart';
import 'package:daily_books/widgets/download_wait.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.11 AC3：下载队列。
///
/// - `DownloadJobStatus` 解析 `queued` / `position`，排队进度文案「排队中（第 N 位）」；
/// - `waitDownloadJob` 排队时把超时放宽到 30 分钟（不会把排队误判成失败）；
/// - 下载队列面板显示运行中 / 排队中 / 最近结束，点取消调 `download.cancel`；
/// - Z-Library 页的「下载队列」卡片显示「下载中 1 · 排队 2」并可打开面板。

void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

/// 按脚本回 `download.status` 的假引擎（脚本用完重复最后一条）。
class _StatusScriptBridge extends NativeBridge {
  _StatusScriptBridge(this.responses) {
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

Map<String, dynamic> _status({
  required String state,
  int position = 0,
  int done = 0,
  int total = 1,
}) {
  return <String, dynamic>{
    'ok': true,
    'state': state,
    'position': position,
    'progress': done / total,
    'current': '',
    'done': done,
    'total': total,
    'results': <Object?>[],
    'ok_count': 0,
    'quota_remaining': null,
    'error': '',
  };
}

/// 队列面板用的假引擎。
class _QueueBridge extends NativeBridge {
  _QueueBridge() {
    available = true;
  }

  final List<String> cancelCalls = <String>[];
  int queueCalls = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'download.queue':
        queueCalls++;
        return <String, dynamic>{
          'ok': true,
          'running': <Map<String, dynamic>>[
            <String, dynamic>{
              'job_id': 'j1',
              'titles': <String>['甲'],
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
          'queued': <Map<String, dynamic>>[
            <String, dynamic>{
              'job_id': 'j2',
              'titles': <String>['乙'],
              'state': 'queued',
              'position': 2,
              'done': 0,
              'total': 1,
              'ok_count': 0,
              'progress': 0,
              'error': '',
              'created_at': 101,
            },
          ],
          'recent': <Map<String, dynamic>>[
            <String, dynamic>{
              'job_id': 'j3',
              'titles': <String>['丙'],
              'state': 'done',
              'position': 0,
              'done': 1,
              'total': 1,
              'ok_count': 1,
              'progress': 1.0,
              'error': '',
              'created_at': 99,
            },
          ],
        };
      case 'download.cancel':
        cancelCalls.add('${params['job_id'] ?? ''}');
        return <String, dynamic>{'ok': true, 'state': 'cancelled'};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// Z-Library 页用的假引擎（含队列）。
class _ZlibQueueBridge extends NativeBridge {
  _ZlibQueueBridge() {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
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
        return <String, dynamic>{
          'ok': true,
          'used': 1,
          'limit': 10,
          'remaining': 9,
        };
      case 'settings.get':
        return <String, dynamic>{'ok': true, 'settings': <String, dynamic>{}};
      case 'download.queue':
        return <String, dynamic>{
          'ok': true,
          'running': <Map<String, dynamic>>[
            <String, dynamic>{
              'job_id': 'j1',
              'titles': <String>['甲'],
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
          'queued': <Map<String, dynamic>>[
            <String, dynamic>{
              'job_id': 'j2',
              'titles': <String>['乙'],
              'state': 'queued',
              'position': 2,
              'done': 0,
              'total': 1,
              'ok_count': 0,
              'progress': 0,
              'error': '',
              'created_at': 101,
            },
            <String, dynamic>{
              'job_id': 'j4',
              'titles': <String>['丁'],
              'state': 'queued',
              'position': 3,
              'done': 0,
              'total': 1,
              'ok_count': 0,
              'progress': 0,
              'error': '',
              'created_at': 102,
            },
          ],
          'recent': <Object?>[],
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test('DownloadJobStatus：解析 queued / position，排队文案「排队中（第 N 位）」', () {
    final DownloadJobStatus q = DownloadJobStatus.fromJson(<String, dynamic>{
      'ok': true,
      'state': 'queued',
      'position': 2,
      'progress': 0,
      'done': 0,
      'total': 1,
      'results': <Object?>[],
      'ok_count': 0,
      'quota_remaining': null,
      'error': '',
    });
    expect(q.queued, isTrue);
    expect(q.position, 2);
    expect(q.finished, isFalse);
    expect(q.progressText, '排队中（第 2 位）');

    final DownloadJobStatus r = DownloadJobStatus.fromJson(<String, dynamic>{
      'ok': true,
      'state': 'running',
      'position': 0,
      'progress': 0.5,
      'done': 1,
      'total': 2,
      'results': <Object?>[],
      'ok_count': 0,
      'quota_remaining': null,
      'error': '',
    });
    expect(r.queued, isFalse);
    expect(r.position, 0);
    expect(r.progressText, '');
    expect(r.finished, isFalse);
  });

  test('waitDownloadJob：排队时把超时放宽到 30 分钟，不会在短超时内就判失败', () async {
    // 前 3 次返回「排队中」，每次回包前真实等待 30ms（合计 90ms > 40ms 超时）。
    // 若排队不放宽超时，会提前判 timeout；放宽后继续轮询直到 done。
    final DownloadJobStatus job = await waitDownloadJob(
      _DelayedBridge(delay: const Duration(milliseconds: 30)),
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
      timeout: const Duration(milliseconds: 40),
    );
    expect(job.state, 'done');
  });

  test('waitDownloadJob：排队期间 onTick 文案「排队中（第 N 位）」', () async {
    final _StatusScriptBridge bridge = _StatusScriptBridge(<Map<String, dynamic>>[
      _status(state: 'queued', position: 2),
      _status(state: 'queued', position: 1),
      _status(state: 'done', done: 1, total: 1),
    ]);
    final List<String> messages = <String>[];
    final DownloadJobStatus job = await waitDownloadJob(
      bridge,
      jobId: 'j1',
      title: '甲',
      tick: const Duration(milliseconds: 1),
      onTick: (DownloadJobStatus status, String message) => messages.add(message),
    );
    expect(job.state, 'done');
    expect(messages, <String>['排队中（第 2 位）', '排队中（第 1 位）']);
  });

  testWidgets('下载队列面板：列出运行中 / 排队中 / 最近结束，点取消调 download.cancel',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _QueueBridge bridge = _QueueBridge();
    await tester.pumpWidget(MaterialApp(
      home: Scaffold(
        body: Builder(
          builder: (BuildContext context) => Center(
            child: ElevatedButton(
              onPressed: () => showDownloadQueueSheet(context, bridge),
              child: const Text('打开队列'),
            ),
          ),
        ),
      ),
    ));
    await tester.tap(find.text('打开队列'));
    // 底部弹层有滑入动画：不带时长的 `pump()` 不前进时间，按钮会落在屏幕外。
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump();

    expect(find.text('下载队列'), findsOneWidget);
    expect(find.text('正在下载'), findsOneWidget);
    expect(find.text('排队中'), findsOneWidget);
    expect(find.text('最近结束'), findsOneWidget);
    expect(find.text('甲'), findsOneWidget);
    expect(find.text('下载中 50%'), findsOneWidget);
    expect(find.text('乙'), findsOneWidget);
    expect(find.text('排队第 2'), findsOneWidget);
    expect(find.text('丙'), findsOneWidget);
    expect(find.text('已完成'), findsOneWidget);
    // 运行中 + 排队中各有一个「取消」。
    expect(find.text('取消'), findsNWidgets(2));

    await tester.tap(find.text('取消').first);
    await tester.pump();
    await tester.pump();
    expect(bridge.cancelCalls, contains('j1'));

    // 关面板：结束 1 秒轮询定时器，避免测试收尾时报 pending timer。
    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();
    expect(find.text('下载队列'), findsNothing);
  });

  testWidgets('Z-Library 页：下载队列卡片显示「下载中 1 · 排队 2」，点开进入面板',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _ZlibQueueBridge bridge = _ZlibQueueBridge();
    await tester.pumpWidget(MaterialApp(home: ZlibraryScreen(bridge: bridge)));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.text('下载队列'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();

    expect(find.text('下载中 1 · 排队 2'), findsOneWidget);
    await tester.tap(find.text('下载中 1 · 排队 2'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 400));
    await tester.pump();
    // 面板打开：能看到队列条目。
    expect(find.text('正在下载'), findsOneWidget);
    expect(find.text('甲'), findsOneWidget);

    await tester.tap(find.byTooltip('关闭'));
    await tester.pumpAndSettle();
    expect(find.text('正在下载'), findsNothing);
  });
}

/// 给每次 `download.status` 回包前加一点真实延时，用来触发「排队放宽超时」。
class _DelayedBridge extends NativeBridge {
  _DelayedBridge({required this.delay}) {
    available = true;
  }

  final Duration delay;
  int _queuedGiven = 0;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    await Future<void>.delayed(delay);
    if (method == 'download.status') {
      _queuedGiven++;
      if (_queuedGiven <= 3) {
        return _status(state: 'queued', position: 3);
      }
      return _status(state: 'done', done: 1, total: 1);
    }
    return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
  }
}
