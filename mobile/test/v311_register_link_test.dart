import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/zlib_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.11 AC5：Z-Library 登录旁的注册链接。
///
/// 用系统浏览器打开 `${当前地址}/registration`（地址为空时用 `https://z-lib.by/registration`），
/// 打开失败提示「没有可用的浏览器」。

void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
}

class _RegisterBridge extends NativeBridge {
  _RegisterBridge({this.address = 'https://z.example', this.configured = false}) {
    available = true;
  }

  final String address;
  final bool configured;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'zlib.status':
        return <String, dynamic>{
          'ok': true,
          'configured': configured,
          'email': 'a@b.c',
          'address': address,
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
          'running': <Object?>[],
          'queued': <Object?>[],
          'recent': <Object?>[],
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 打开发送 `launchUrl` 的平台通道并返回捕获到的 url。
class _UrlLauncherMock {
  static const MethodChannel channel = MethodChannel('plugins.flutter.io/url_launcher');

  final List<String> urls = <String>[];
  bool openOk = true;

  void install() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (MethodCall call) async {
      if (call.method == 'launch') {
        final Map<Object?, Object?> args =
            (call.arguments as Map<Object?, Object?>);
        urls.add('${args['url'] ?? ''}');
        return openOk;
      }
      return null;
    });
  }

  void uninstall() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('账号卡有「去 Z-Library 注册」，点击用外部浏览器打开 <地址>/registration',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _UrlLauncherMock mock = _UrlLauncherMock()..install();
    addTearDown(mock.uninstall);
    await tester.pumpWidget(MaterialApp(
      home: ZlibraryScreen(bridge: _RegisterBridge(address: 'https://z.example')),
    ));
    await tester.pumpAndSettle();

    final Finder register = find.text('没有账号？去 Z-Library 注册');
    expect(register, findsOneWidget);
    await tester.dragUntilVisible(
      register,
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(register);
    await tester.pumpAndSettle();

    expect(mock.urls, <String>['https://z.example/registration']);
  });

  testWidgets('地址为空时用 https://z-lib.by/registration', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _UrlLauncherMock mock = _UrlLauncherMock()..install();
    addTearDown(mock.uninstall);
    await tester.pumpWidget(MaterialApp(
      home: ZlibraryScreen(bridge: _RegisterBridge(address: '')),
    ));
    await tester.pumpAndSettle();

    final Finder register = find.text('没有账号？去 Z-Library 注册');
    await tester.dragUntilVisible(
      register,
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(register);
    await tester.pumpAndSettle();

    expect(mock.urls, <String>['https://z-lib.by/registration']);
  });

  testWidgets('已登录时显示「注册新账号」', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _UrlLauncherMock mock = _UrlLauncherMock()..install();
    addTearDown(mock.uninstall);
    await tester.pumpWidget(MaterialApp(
      home: ZlibraryScreen(bridge: _RegisterBridge(configured: true)),
    ));
    await tester.pumpAndSettle();

    expect(find.text('注册新账号'), findsOneWidget);
  });

  testWidgets('浏览器打不开时提示「没有可用的浏览器」', (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final _UrlLauncherMock mock = _UrlLauncherMock()..openOk = false;
    mock.install();
    addTearDown(mock.uninstall);
    await tester.pumpWidget(MaterialApp(
      home: ZlibraryScreen(bridge: _RegisterBridge()),
    ));
    await tester.pumpAndSettle();

    final Finder register = find.text('没有账号？去 Z-Library 注册');
    await tester.dragUntilVisible(
      register,
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();
    await tester.tap(register);
    await tester.pumpAndSettle();

    expect(find.text('没有可用的浏览器'), findsOneWidget);
  });
}
