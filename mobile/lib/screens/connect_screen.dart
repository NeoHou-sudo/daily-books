import 'package:flutter/material.dart';

import '../api/api_client.dart';
import '../api/session_store.dart';
import '../theme/app_theme.dart';

/// 首次进入 / 退出登录后的连接页：填后端地址 + 管理密码。
///
/// 通过 `GET /api/auth/status` 测试连通性，通过 `POST /api/auth/login` 登录。
/// 如果后端还没初始化（initialised=false），会改用 `POST /api/auth/setup`。
class ConnectScreen extends StatefulWidget {
  const ConnectScreen({
    super.key,
    required this.store,
    required this.onConnected,
    this.initialBaseUrl = '',
    this.message = '',
  });

  final SessionStore store;
  final ValueChanged<ApiClient> onConnected;
  final String initialBaseUrl;
  final String message;

  @override
  State<ConnectScreen> createState() => _ConnectScreenState();
}

class _ConnectScreenState extends State<ConnectScreen> {
  static const String _defaultBaseUrl = 'http://192.168.1.10:8000';

  late final TextEditingController _baseUrlController;
  final TextEditingController _passwordController = TextEditingController();

  bool _busy = false;
  bool? _initialised;
  String _hint = '';
  String _error = '';

  @override
  void initState() {
    super.initState();
    _baseUrlController = TextEditingController(
      text: widget.initialBaseUrl.isEmpty
          ? _defaultBaseUrl
          : widget.initialBaseUrl,
    );
    _error = widget.message;
    if (widget.initialBaseUrl.isNotEmpty) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        _testConnection(silent: true);
      });
    }
  }

  @override
  void dispose() {
    _baseUrlController.dispose();
    _passwordController.dispose();
    super.dispose();
  }

  String get _baseUrl =>
      ApiClient.normalizeBaseUrl(_baseUrlController.text.trim());

  Future<ApiClient> _createClient() async {
    return ApiClient(
      baseUrl: _baseUrl,
      store: widget.store,
      cookie: await widget.store.loadCookie(),
    );
  }

  void _showError(String message) {
    if (!mounted) return;
    setState(() {
      _hint = '';
      _error = message;
      _busy = false;
    });
  }

  /// 只做连通性测试：GET /api/auth/status。
  Future<void> _testConnection({bool silent = false}) async {
    if (_baseUrl.isEmpty) {
      _showError('请填写后端地址，例如 http://192.168.1.10:8000');
      return;
    }
    if (!silent) {
      setState(() {
        _busy = true;
        _error = '';
        _hint = '';
      });
    }
    try {
      final ApiClient client = await _createClient();
      final status = await client.authStatus();
      if (!mounted) return;
      setState(() {
        _initialised = status.initialised;
        _hint = status.loggedIn
            ? '后端已连通，当前已是登录状态。'
            : (status.initialised
                ? '后端已连通，请输入管理密码登录。'
                : '后端已连通，但还没设置管理密码，输入密码后将为你完成初始化。');
        _error = '';
        _busy = false;
      });
      if (status.loggedIn) {
        await widget.store.saveBaseUrl(_baseUrl);
        widget.onConnected(client);
      }
    } on ApiException catch (error) {
      _showError(error.message);
    }
  }

  /// 登录（后端未初始化时自动改为 setup）。
  Future<void> _submit() async {
    if (_baseUrl.isEmpty) {
      _showError('请填写后端地址，例如 http://192.168.1.10:8000');
      return;
    }
    final String password = _passwordController.text;
    if (password.isEmpty) {
      _showError('请输入管理密码');
      return;
    }
    setState(() {
      _busy = true;
      _error = '';
    });
    try {
      final ApiClient client = await _createClient();
      final status = await client.authStatus();
      if (!mounted) return;
      setState(() => _initialised = status.initialised);
      if (status.loggedIn) {
        await widget.store.saveBaseUrl(_baseUrl);
        widget.onConnected(client);
        return;
      }
      if (status.initialised) {
        await client.login(password);
      } else {
        if (password.length < 6) {
          _showError('首次设置的管理密码至少 6 位。');
          return;
        }
        await client.setup(password);
      }
      await widget.store.saveBaseUrl(_baseUrl);
      if (!mounted) return;
      widget.onConnected(client);
    } on ApiException catch (error) {
      _showError(error.message);
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: Center(
          child: SingleChildScrollView(
            padding: const EdgeInsets.all(24),
            child: ConstrainedBox(
              constraints: const BoxConstraints(maxWidth: 460),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: <Widget>[
                  const _ConnectHeader(),
                  const SizedBox(height: 20),
                  _buildNotice(),
                  const SizedBox(height: 20),
                  TextField(
                    controller: _baseUrlController,
                    keyboardType: TextInputType.url,
                    autocorrect: false,
                    enableSuggestions: false,
                    textInputAction: TextInputAction.next,
                    decoration: const InputDecoration(
                      labelText: '后端地址',
                      hintText: 'http://192.168.1.10:8000',
                      prefixIcon: Icon(Icons.link),
                      border: OutlineInputBorder(),
                      helperText: '后端跑在你的电脑/NAS 上，填写它的局域网地址',
                    ),
                  ),
                  const SizedBox(height: 10),
                  Row(
                    children: <Widget>[
                      OutlinedButton.icon(
                        onPressed:
                            _busy ? null : () => _testConnection(),
                        icon: const Icon(Icons.wifi_tethering, size: 18),
                        label: const Text('测试连通性'),
                      ),
                      const SizedBox(width: 10),
                      if (_busy)
                        const SizedBox(
                          width: 18,
                          height: 18,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        ),
                    ],
                  ),
                  const SizedBox(height: 16),
                  TextField(
                    controller: _passwordController,
                    obscureText: true,
                    autocorrect: false,
                    enableSuggestions: false,
                    textInputAction: TextInputAction.done,
                    onSubmitted: (_) => _submit(),
                    decoration: const InputDecoration(
                      labelText: '管理密码',
                      prefixIcon: Icon(Icons.lock_outline),
                      border: OutlineInputBorder(),
                    ),
                  ),
                  const SizedBox(height: 18),
                  if (_error.isNotEmpty) ...<Widget>[
                    _MessageBox(
                      message: _error,
                      color: kDanger,
                      background: const Color(0xFFF7E3DF),
                      icon: Icons.error_outline,
                    ),
                    const SizedBox(height: 12),
                  ],
                  if (_hint.isNotEmpty) ...<Widget>[
                    _MessageBox(
                      message: _hint,
                      color: kSuccess,
                      background: const Color(0xFFE6F0E3),
                      icon: Icons.check_circle_outline,
                    ),
                    const SizedBox(height: 12),
                  ],
                  ElevatedButton(
                    onPressed: _busy ? null : _submit,
                    style: ElevatedButton.styleFrom(
                      backgroundColor: kPrimary,
                      foregroundColor: Colors.white,
                      minimumSize: const Size.fromHeight(48),
                    ),
                    child: _busy
                        ? const Text('正在连接…')
                        : Text(_initialised == false ? '设置密码并连接' : '登录并连接'),
                  ),
                  const SizedBox(height: 12),
                  const Text(
                    '密码只保存在你的后端（哈希后入库），App 不会上传到任何第三方。',
                    textAlign: TextAlign.center,
                    style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
                  ),
                ],
              ),
            ),
          ),
        ),
      ),
    );
  }

  Widget _buildNotice() {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: const Color(0xFFF0E4D2),
        borderRadius: BorderRadius.circular(12),
      ),
      child: const Text(
        '本 App 只是远程客户端。书单和线上书库的数据来自你的后端服务，'
        '真正的 Z-Library 登录与下载由后端那台电脑上的 Python + Playwright 完成，'
        '文件保存在后端的下载目录里，不会存到手机。',
        style: TextStyle(fontSize: 12, color: kInk, height: 1.6),
      ),
    );
  }
}

class _ConnectHeader extends StatelessWidget {
  const _ConnectHeader();

  @override
  Widget build(BuildContext context) {
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: <Widget>[
        Container(
          width: 56,
          height: 56,
          alignment: Alignment.center,
          decoration: BoxDecoration(
            color: kPrimary,
            borderRadius: BorderRadius.circular(16),
          ),
          child: const Icon(Icons.auto_stories, color: Colors.white, size: 30),
        ),
        const SizedBox(height: 14),
        const Text(
          '每日书单',
          style: TextStyle(
            fontSize: 26,
            fontWeight: FontWeight.w700,
            color: kInk,
          ),
        ),
        const SizedBox(height: 4),
        const Text(
          '连接你自己的后端，浏览书单并远程下载',
          style: TextStyle(fontSize: 13, color: kMuted),
        ),
      ],
    );
  }
}

class _MessageBox extends StatelessWidget {
  const _MessageBox({
    required this.message,
    required this.color,
    required this.background,
    required this.icon,
  });

  final String message;
  final Color color;
  final Color background;
  final IconData icon;

  @override
  Widget build(BuildContext context) {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: background,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Icon(icon, size: 18, color: color),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              message,
              style: TextStyle(fontSize: 12, color: color, height: 1.5),
            ),
          ),
        ],
      ),
    );
  }
}
