import 'package:flutter/material.dart';

import '../api/api_client.dart';
import '../api/models.dart';
import '../api/session_store.dart';
import '../theme/app_theme.dart';
import '../widgets/quota_bar.dart';

/// 设置：后端地址、剩余额度、每日推荐本数、退出登录。
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.client,
    required this.store,
    required this.onLoggedOut,
  });

  final ApiClient client;
  final SessionStore store;
  final VoidCallback onLoggedOut;

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  Quota? _quota;
  int _bookCount = 10;
  int _savedBookCount = 10;
  bool _loading = true;
  bool _saving = false;
  String _error = '';

  @override
  void initState() {
    super.initState();
    _load();
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final Quota quota = await widget.client.quota();
      Map<String, dynamic> settings = const <String, dynamic>{};
      try {
        settings = await widget.client.settings();
      } on ApiException {
        // 设置读不到时只影响推荐本数展示，不影响额度。
      }
      if (!mounted) return;
      setState(() {
        _quota = quota;
        final Object? count = settings['book_count'];
        if (count is num) {
          _bookCount = count.toInt().clamp(1, 50).toInt();
          _savedBookCount = _bookCount;
        }
        _loading = false;
      });
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onLoggedOut();
        return;
      }
      setState(() {
        _error = error.message;
        _loading = false;
      });
    }
  }

  Future<void> _saveBookCount() async {
    setState(() => _saving = true);
    try {
      await widget.client.updateSettings(<String, dynamic>{
        'book_count': _bookCount,
      });
      if (!mounted) return;
      setState(() {
        _savedBookCount = _bookCount;
        _saving = false;
      });
      _showSnack('已保存：每天推荐 $_bookCount 本');
    } on ApiException catch (error) {
      if (!mounted) return;
      if (error.unauthorized) {
        widget.onLoggedOut();
        return;
      }
      setState(() => _saving = false);
      _showSnack(error.message);
    }
  }

  Future<void> _editBaseUrl() async {
    String draft = widget.client.baseUrl;
    final String? value = await showDialog<String>(
      context: context,
      builder: (BuildContext dialogContext) {
        return AlertDialog(
          title: const Text('修改后端地址'),
          content: TextFormField(
            initialValue: draft,
            keyboardType: TextInputType.url,
            autocorrect: false,
            enableSuggestions: false,
            onChanged: (String text) => draft = text,
            decoration: const InputDecoration(
              labelText: '后端地址',
              hintText: 'http://192.168.1.10:8000',
              border: OutlineInputBorder(),
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(draft.trim()),
              child: const Text('保存'),
            ),
          ],
        );
      },
    );
    if (!mounted || value == null || value.isEmpty) return;

    final String normalized = ApiClient.normalizeBaseUrl(value);
    if (normalized == widget.client.baseUrl) return;
    await widget.store.saveBaseUrl(normalized);
    await widget.store.clearCookie();
    if (!mounted) return;
    _showSnack('地址已更新，需要重新登录');
    widget.onLoggedOut();
  }

  Future<void> _logout() async {
    final bool? confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) {
        return AlertDialog(
          title: const Text('退出登录'),
          content: const Text('退出后需要重新输入管理密码，确定吗？'),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(false),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(true),
              child: const Text('退出'),
            ),
          ],
        );
      },
    );
    if (!mounted || confirmed != true) return;

    try {
      await widget.client.logout();
    } on ApiException {
      // 后端不可达时也把本地 Cookie 清掉。
    }
    await widget.store.clearCookie();
    if (!mounted) return;
    widget.onLoggedOut();
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text(message)),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(
        title: const Text('设置'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading ? null : _load,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: RefreshIndicator(
        onRefresh: _load,
        child: ListView(
          physics: const AlwaysScrollableScrollPhysics(),
          padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
          children: <Widget>[
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 20),
                child: Center(
                  child: CircularProgressIndicator(color: kPrimary),
                ),
              ),
            if (_error.isNotEmpty) ...<Widget>[
              _errorBox(_error),
              const SizedBox(height: 12),
            ],
            _card('后端', <Widget>[
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: const Icon(Icons.dns_outlined, color: kMuted),
                title: const Text('后端地址'),
                subtitle: Text(widget.client.baseUrl),
                trailing: TextButton(
                  onPressed: _editBaseUrl,
                  child: const Text('修改'),
                ),
              ),
              const Divider(height: 1),
              const ListTile(
                contentPadding: EdgeInsets.zero,
                leading: Icon(Icons.cloud_outlined, color: kMuted),
                title: Text('下载位置'),
                subtitle: Text('文件保存在后端那台机器的下载目录，不在手机上'),
              ),
            ]),
            _card('下载额度', <Widget>[
              if (_quota == null)
                const Padding(
                  padding: EdgeInsets.symmetric(vertical: 12),
                  child: Text(
                    '还没有拿到额度信息，可点右上角刷新。',
                    style: TextStyle(fontSize: 12, color: kMuted),
                  ),
                )
              else
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: QuotaBar(
                    used: _quota!.used,
                    limit: _quota!.limit,
                    remaining: _quota!.remaining,
                    resetText: _quota!.resetText,
                  ),
                ),
            ]),
            _card('推荐本数', <Widget>[
              Row(
                children: <Widget>[
                  const Text(
                    '每日推荐本数',
                    style: TextStyle(fontSize: 14, color: kInk),
                  ),
                  const Spacer(),
                  Text(
                    '$_bookCount 本',
                    style: const TextStyle(
                      fontSize: 14,
                      color: kPrimary,
                      fontWeight: FontWeight.w600,
                    ),
                  ),
                ],
              ),
              Slider(
                value: _bookCount.toDouble(),
                min: 1,
                max: 50,
                divisions: 49,
                label: '$_bookCount',
                activeColor: kPrimary,
                onChanged: _saving
                    ? null
                    : (double value) =>
                        setState(() => _bookCount = value.round()),
              ),
              Row(
                children: <Widget>[
                  const Expanded(
                    child: Text(
                      '保存后，需要重新生成今日书单才会按新本数推荐。',
                      style: TextStyle(
                        fontSize: 11,
                        color: kMuted,
                        height: 1.4,
                      ),
                    ),
                  ),
                  TextButton(
                    onPressed: (_saving || _bookCount == _savedBookCount)
                        ? null
                        : _saveBookCount,
                    child: Text(_saving ? '保存中…' : '保存'),
                  ),
                ],
              ),
            ]),
            _card('账号', <Widget>[
              ListTile(
                contentPadding: EdgeInsets.zero,
                leading: const Icon(Icons.logout, color: kDanger),
                title: const Text(
                  '退出登录',
                  style: TextStyle(color: kDanger),
                ),
                onTap: _logout,
              ),
            ]),
            _card('关于', <Widget>[
              const Text(
                '每日书单 App 1.3.0',
                style: TextStyle(fontSize: 14, color: kInk),
              ),
              const SizedBox(height: 6),
              const Text(
                '本 App 只是远程客户端：书单和线上书库数据来自你的后端服务，'
                '下载动作由后端那台机器上的浏览器自动化完成，'
                '文件保存在后端的下载目录里，不会存到手机。',
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.6),
              ),
            ]),
          ],
        ),
      ),
    );
  }

  Widget _card(String title, List<Widget> children) {
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.fromLTRB(14, 12, 14, 8),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Text(
            title,
            style: const TextStyle(
              fontSize: 12,
              color: kMuted,
              letterSpacing: 1,
            ),
          ),
          const SizedBox(height: 6),
          ...children,
        ],
      ),
    );
  }

  Widget _errorBox(String message) {
    return Container(
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: const Color(0xFFF7E3DF),
        borderRadius: BorderRadius.circular(12),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          const Icon(Icons.error_outline, size: 18, color: kDanger),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              message,
              style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5),
            ),
          ),
        ],
      ),
    );
  }
}
