import 'package:flutter/material.dart';

import 'api/api_client.dart';
import 'api/models.dart';
import 'api/session_store.dart';
import 'screens/connect_screen.dart';
import 'screens/home_shell.dart';
import 'theme/app_theme.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  runApp(const DailyBooksApp());
}

class DailyBooksApp extends StatelessWidget {
  const DailyBooksApp({super.key});

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: '每日书单',
      debugShowCheckedModeBanner: false,
      theme: buildAppTheme(),
      home: const StartupGate(),
    );
  }
}

/// 启动时读取本地保存的后端地址和 Cookie：
/// - 没有地址或未登录 → 连接页
/// - 已登录 → 主框架
/// - 后端连不上 → 连接页并提示原因
class StartupGate extends StatefulWidget {
  const StartupGate({super.key});

  @override
  State<StartupGate> createState() => _StartupGateState();
}

class _StartupResult {
  const _StartupResult({
    this.client,
    this.needsConnect = false,
    this.message = '',
    this.baseUrl = '',
  });

  final ApiClient? client;
  final bool needsConnect;
  final String message;
  final String baseUrl;
}

class _StartupGateState extends State<StartupGate> {
  final SessionStore _store = SessionStore();
  late Future<_StartupResult> _future;

  @override
  void initState() {
    super.initState();
    _future = _bootstrap();
  }

  Future<_StartupResult> _bootstrap() async {
    final String? baseUrl = await _store.loadBaseUrl();
    if (baseUrl == null || baseUrl.isEmpty) {
      return const _StartupResult(needsConnect: true);
    }
    final String? cookie = await _store.loadCookie();
    final ApiClient client = ApiClient(
      baseUrl: baseUrl,
      store: _store,
      cookie: cookie,
    );
    try {
      final AuthStatus status = await client.authStatus();
      if (status.loggedIn) {
        return _StartupResult(client: client);
      }
      return _StartupResult(
        client: client,
        needsConnect: true,
        baseUrl: baseUrl,
      );
    } on ApiException catch (error) {
      return _StartupResult(
        client: client,
        needsConnect: true,
        baseUrl: baseUrl,
        message: error.message,
      );
    }
  }

  void _restart() {
    setState(() {
      _future = _bootstrap();
    });
  }

  @override
  Widget build(BuildContext context) {
    return FutureBuilder<_StartupResult>(
      future: _future,
      builder: (BuildContext context, AsyncSnapshot<_StartupResult> snapshot) {
        if (snapshot.connectionState != ConnectionState.done) {
          return const _SplashScreen();
        }
        if (snapshot.hasError) {
          return ConnectScreen(
            store: _store,
            onConnected: (_) => _restart(),
            message: '启动失败：${snapshot.error}',
          );
        }
        final _StartupResult? result = snapshot.data;
        if (result == null) {
          return ConnectScreen(
            store: _store,
            onConnected: (_) => _restart(),
          );
        }
        if (result.client != null && !result.needsConnect) {
          return HomeShell(
            client: result.client!,
            store: _store,
            onLoggedOut: _restart,
          );
        }
        return ConnectScreen(
          store: _store,
          initialBaseUrl: result.baseUrl,
          message: result.message,
          onConnected: (_) => _restart(),
        );
      },
    );
  }
}

class _SplashScreen extends StatelessWidget {
  const _SplashScreen();

  @override
  Widget build(BuildContext context) {
    return const Scaffold(
      body: Center(
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(Icons.auto_stories, size: 48, color: kPrimary),
            SizedBox(height: 16),
            SizedBox(
              width: 24,
              height: 24,
              child: CircularProgressIndicator(
                strokeWidth: 2.5,
                color: kPrimary,
              ),
            ),
            SizedBox(height: 12),
            Text('正在连接后端…', style: TextStyle(color: kMuted)),
          ],
        ),
      ),
    );
  }
}
