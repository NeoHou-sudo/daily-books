import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';

/// Z-Library：登录 / 退出、获取最新网址、搜索与下载、下载记录。
///
/// 所有网络请求都在 Rust 引擎里完成；引擎不可用时只显示提示，不抛异常。
class ZlibraryScreen extends StatefulWidget {
  const ZlibraryScreen({super.key, this.bridge});

  final NativeBridge? bridge;

  @override
  State<ZlibraryScreen> createState() => _ZlibraryScreenState();
}

class _ZlibraryScreenState extends State<ZlibraryScreen> {
  final TextEditingController _emailController = TextEditingController();
  final TextEditingController _passwordController = TextEditingController();
  final TextEditingController _keywordController = TextEditingController();

  bool _loading = true;
  String _loadError = '';
  bool _busy = false;
  String _busyKind = '';
  String _message = '';
  bool _messageOk = true;

  bool _configured = false;
  String _email = '';
  String _address = '';
  String _addressSource = '';
  Map<String, dynamic> _quota = const <String, dynamic>{};

  bool _searched = false;
  bool _searching = false;
  String _searchError = '';
  List<Map<String, dynamic>> _cards = const <Map<String, dynamic>>[];
  final Set<int> _picked = <int>{};

  bool _downloading = false;
  List<Map<String, dynamic>> _downloadResults =
      const <Map<String, dynamic>>[];

  bool _showHistory = false;
  List<Map<String, dynamic>> _history = const <Map<String, dynamic>>[];
  bool _historyLoading = false;
  String _historyError = '';

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    _load();
  }

  @override
  void dispose() {
    _emailController.dispose();
    _passwordController.dispose();
    _keywordController.dispose();
    super.dispose();
  }

  // ------------------------------------------------------------ 状态加载

  Future<void> _load() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      setState(() {
        _loading = false;
        _busy = false;
      });
      return;
    }
    final Map<String, dynamic> res = await bridge.call('zlib.status');
    if (!mounted) return;
    setState(() {
      _loading = false;
      if (res['ok'] != true) {
        _loadError = '${res['error'] ?? '读取 Z-Library 状态失败'}';
        return;
      }
      _loadError = '';
      _configured = res['configured'] == true;
      _email = '${res['email'] ?? ''}';
      _address = '${res['address'] ?? ''}';
      _addressSource = '${res['address_source'] ?? ''}';
      final Object? quota = res['quota'];
      _quota = quota is Map ? Map<String, dynamic>.from(quota) : <String, dynamic>{};
    });
    if (_configured) {
      await _refreshQuota();
    }
  }

  Future<void> _refreshQuota() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final Map<String, dynamic> res = await bridge.call('zlib.quota');
    if (!mounted) return;
    if (res['ok'] == true) {
      setState(() {
        _quota = Map<String, dynamic>.from(res);
        _message = '下载额度已刷新：已用 ${_quota['used'] ?? 0} / ${_quota['limit'] ?? 0}，剩余 ${_quota['remaining'] ?? 0}';
        _messageOk = true;
      });
    }
  }

  String _addressSourceLabel(String source) {
    switch (source) {
      case 'config':
        return '配置';
      case 'probe':
      case 'mirror':
      case 'eapi':
        return '探测';
      case 'seed':
        return '默认';
      case 'mail':
        return '邮箱入口';
      default:
        return source.isEmpty ? '未知' : source;
    }
  }

  // ------------------------------------------------------------ 登录 / 退出

  Future<void> _login() async {
    if (_busy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final String email = _emailController.text.trim();
    final String password = _passwordController.text;
    if (email.isEmpty) {
      _notify('请输入 Z-Library 邮箱');
      return;
    }
    if (password.isEmpty) {
      _notify('请输入密码');
      return;
    }
    setState(() {
      _busy = true;
      _busyKind = 'login';
      _message = '';
    });
    final Map<String, dynamic> res =
        await bridge.call('zlib.login', <String, dynamic>{
      'email': email,
      'password': password,
    });
    if (!mounted) return;
    setState(() {
      _busy = false;
      _busyKind = '';
    });
    if (res['ok'] != true) {
      final String error = '${res['error'] ?? '登录失败'}';
      if (error.contains('拦截') || error.contains('503') || error.contains('403')) {
        // 入口被人机验证拦住：后端已经自动换过一次入口，仍失败就一键换入口。
        _notifyWithAction(error, '获取最新网址', _refreshAddress);
      } else {
        _notify(error);
      }
      return;
    }
    _showSnack('Z-Library 登录成功');
    await _load();
  }

  Future<void> _logout() async {
    if (_busy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final bool? confirmed = await _confirm(
      '退出 Z-Library',
      '退出后将无法使用 Z-Library 搜索与下载，确定退出登录吗？',
      '退出登录',
    );
    if (confirmed != true || !mounted) return;
    setState(() {
      _busy = true;
      _busyKind = 'logout';
      _message = '';
    });
    final Map<String, dynamic> res = await bridge.call('zlib.logout');
    if (!mounted) return;
    setState(() {
      _busy = false;
      _busyKind = '';
    });
    if (res['ok'] != true) {
      _notify('${res['error'] ?? '退出失败'}');
      return;
    }
    _showSnack('已退出 Z-Library 账号');
    _cards = const <Map<String, dynamic>>[];
    _picked.clear();
    await _load();
  }

  // ------------------------------------------------------------ 获取最新网址

  Future<void> _refreshAddress() async {
    if (_busy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    setState(() {
      _busy = true;
      _busyKind = 'addr';
      _message = '';
    });
    final Map<String, dynamic> res = await bridge.call(
      'zlib.address.refresh',
      // force：用户点这个按钮就是要重新探测，不走 6 小时缓存。
      <String, dynamic>{'method': 'auto', 'force': true},
    );
    if (!mounted) return;
    setState(() {
      _busy = false;
      _busyKind = '';
    });
    if (res['ok'] != true) {
      // 失败只提示错误，不清空原来的地址。
      _notify('${res['error'] ?? '获取最新网址失败'}');
      await _load();
      return;
    }
    _showSnack('Z-Library 入口已更新');
    await _load();
  }

  // ------------------------------------------------------------ 搜索

  Future<void> _search() async {
    if (_searching || _downloading) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (!_configured) {
      _showSnack('请先登录 Z-Library');
      return;
    }
    final String keyword = _keywordController.text.trim();
    if (keyword.isEmpty) {
      _showSnack('请输入搜索关键词');
      return;
    }
    setState(() {
      _searching = true;
      _searchError = '';
      _cards = const <Map<String, dynamic>>[];
      _picked.clear();
      _downloadResults = const <Map<String, dynamic>>[];
    });
    final Map<String, dynamic> res =
        await bridge.call('zlib.search', <String, dynamic>{'keyword': keyword});
    if (!mounted) return;
    if (res['ok'] != true) {
      final String error = '${res['error'] ?? '搜索失败'}';
      setState(() {
        _searching = false;
        _searched = true;
        _searchError = error;
      });
      if (error.contains('拦截') || error.contains('503') || error.contains('403')) {
        // 入口被拦：后端已自动换过一次入口，仍失败就一键换入口。
        _notifyWithAction(error, '获取最新网址', _refreshAddress);
      }
      return;
    }
    setState(() {
      _searching = false;
      _searched = true;
      if (res['ok'] != true) {
        final String error = '${res['error'] ?? '搜索失败'}';
        _searchError = error;
        return;
      }
      final Object? raw = res['cards'];
      _cards = raw is List
          ? raw.whereType<Map>().map((Map e) => Map<String, dynamic>.from(e)).toList()
          : <Map<String, dynamic>>[];
    });
  }

  bool _pickedAt(int index) => _picked.contains(index);

  void _togglePick(int index, bool value) {
    setState(() {
      if (value) {
        _picked.add(index);
      } else {
        _picked.remove(index);
      }
    });
  }

  // ------------------------------------------------------------ 下载

  Future<void> _downloadPicked() async {
    if (_downloading || _busy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (!_configured) {
      _showSnack('请先登录 Z-Library');
      return;
    }
    final List<String> titles = <String>[
      for (int i = 0; i < _cards.length; i++)
        if (_picked.contains(i)) '${_cards[i]['title'] ?? ''}',
    ];
    final List<String> valid =
        titles.where((String t) => t.trim().isNotEmpty).toList();
    if (valid.isEmpty) {
      _showSnack('请先勾选要下载的书');
      return;
    }
    setState(() {
      _downloading = true;
      _downloadResults = const <Map<String, dynamic>>[];
    });
    final Map<String, dynamic> res =
        await bridge.call('download.run', <String, dynamic>{'titles': valid});
    if (!mounted) return;
    setState(() {
      _downloading = false;
      if (res['ok'] != true) {
        _searchError = '${res['error'] ?? '下载失败'}';
        return;
      }
      final Object? raw = res['results'];
      _downloadResults = raw is List
          ? raw.whereType<Map>().map((Map e) => Map<String, dynamic>.from(e)).toList()
          : <Map<String, dynamic>>[];
    });
  }

  // ------------------------------------------------------------ 下载记录

  Future<void> _toggleHistory() async {
    if (_historyLoading) return;
    if (_showHistory) {
      setState(() => _showHistory = false);
      return;
    }
    final NativeBridge? bridge = _bridge;
    setState(() {
      _showHistory = true;
      _historyLoading = true;
      _historyError = '';
    });
    if (bridge == null) {
      setState(() {
        _historyLoading = false;
        _historyError = '需要本机引擎';
      });
      return;
    }
    final Map<String, dynamic> res =
        await bridge.call('download.history', <String, dynamic>{'limit': 50});
    if (!mounted) return;
    setState(() {
      _historyLoading = false;
      if (res['ok'] != true) {
        _historyError = '${res['error'] ?? '读取下载记录失败'}';
        return;
      }
      final Object? raw = res['items'];
      _history = raw is List
          ? raw.whereType<Map>().map((Map e) => Map<String, dynamic>.from(e)).toList()
          : <Map<String, dynamic>>[];
    });
  }

  // ------------------------------------------------------------ 交互辅助

  Future<bool> _confirm(String title, String message, String actionLabel) async {
    final bool? result = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: Text(title),
        content: Text(message),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('取消'),
          ),
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: Text(actionLabel),
          ),
        ],
      ),
    );
    return result == true;
  }

  void _notify(String message) {
    if (!mounted) return;
    setState(() {
      _message = message;
      _messageOk = false;
    });
    _showSnack(message);
  }

  void _notifyWithAction(String message, String actionLabel, VoidCallback action) {
    if (!mounted) return;
    setState(() {
      _message = message;
      _messageOk = false;
    });
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(
      content: Text(message),
      action: SnackBarAction(label: actionLabel, onPressed: action),
    ));
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  String _text(Object? raw) => '${raw ?? ''}';

  double _num(Object? raw) {
    if (raw is num) return raw.toDouble();
    if (raw is String) return double.tryParse(raw) ?? 0;
    return 0;
  }

  String _fmtSize(Object? raw) {
    if (raw is! num) return '';
    final double value = raw.toDouble();
    if (value <= 0) return '';
    if (value < 1024) return '${value.round()} B';
    if (value < 1024 * 1024) return '${(value / 1024).toStringAsFixed(1)} KB';
    if (value < 1024 * 1024 * 1024) {
      return '${(value / (1024 * 1024)).toStringAsFixed(2)} MB';
    }
    return '${(value / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
  }

  String _fmtTime(Object? raw) {
    if (raw is! num) return _text(raw);
    final double value = raw.toDouble();
    if (value <= 0) return '';
    final DateTime dt = DateTime.fromMillisecondsSinceEpoch(
      value > 100000000000 ? value.round() : (value * 1000).round(),
    );
    String two(int n) => n.toString().padLeft(2, '0');
    return '${dt.year}-${two(dt.month)}-${two(dt.day)} ${two(dt.hour)}:${two(dt.minute)}';
  }

  String _cardSub(Map<String, dynamic> card) {
    final String ext = _text(card['extension']);
    final String ratingText = _num(card['rating']) > 0
        ? '评分 ${_num(card['rating']).toStringAsFixed(1)}'
        : '';
    final String sizeText = _fmtSize(card['filesize']);
    final List<String> parts = <String>[
      _text(card['year']),
      _text(card['language']),
      ext.toUpperCase(),
      sizeText,
      ratingText,
    ].where((String s) => s.isNotEmpty).toList();
    return parts.join(' · ');
  }

  // ------------------------------------------------------------ 视图

  @override
  Widget build(BuildContext context) {
    final NativeBridge? bridge = _bridge;
    return Scaffold(
      appBar: AppBar(
        title: const Text('Z-Library'),
        actions: <Widget>[
          IconButton(
            onPressed: _loading || _busy || _downloading ? null : _load,
            tooltip: '刷新',
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          if (bridge == null) _engineNote(),
          if (_loading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 20),
              child: Center(child: CircularProgressIndicator(color: kPrimary)),
            ),
          if (_loadError.isNotEmpty) _errorBox(_loadError),
          _statusCard(),
          _accountCard(),
          _searchCard(),
          if (_downloadResults.isNotEmpty) _downloadResultsCard(),
          _historyCard(),
          const SizedBox(height: 12),
          Text(
            '密码只保存在本机加密存储里，不会出现在设置列表或备份明文中。',
            style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
          ),
        ],
      ),
    );
  }

  Widget _engineNote() {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Container(
        padding: const EdgeInsets.all(12),
        decoration: BoxDecoration(
          color: kPaper,
          borderRadius: BorderRadius.circular(10),
          border: Border.all(color: kLine),
        ),
        child: Row(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Icon(Icons.memory, size: 18, color: kMuted),
            const SizedBox(width: 8),
            Expanded(
              child: Text(
                '需要本机引擎：当前未加载 libdailybooks.so，Z-Library 功能暂不可用。',
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
              ),
            ),
          ],
        ),
      ),
    );
  }

  Widget _statusCard() {
    final int limit = _quota['limit'] is num ? _quota['limit'].toInt() : 0;
    final int used = _quota['used'] is num ? _quota['used'].toInt() : 0;
    final int remaining = _quota['remaining'] is num
        ? _quota['remaining'].toInt()
        : (limit - used).clamp(0, 1 << 30);
    final double pct = limit > 0 ? (used / limit) * 100 : 0;
    return _card('账号状态', <Widget>[
      Row(
        children: <Widget>[
          Text('登录状态', style: TextStyle(fontSize: 13, color: kInk)),
          const Spacer(),
          _pill(_configured ? '已登录' : '未登录', _configured),
        ],
      ),
      if (_configured && _email.isNotEmpty) ...<Widget>[
        const SizedBox(height: 6),
        Text('邮箱 $_email',
            style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
      ],
      const SizedBox(height: 8),
      Text('当前网址', style: TextStyle(fontSize: 13, color: kInk)),
      const SizedBox(height: 2),
      Text(_address.isEmpty ? '尚未获取' : _address,
          style: TextStyle(fontSize: 12, color: kMuted, height: 1.5,
              wordSpacing: 0)),
      const SizedBox(height: 4),
      Text('来源：${_addressSourceLabel(_addressSource)}',
          style: TextStyle(fontSize: 12, color: kMuted)),
      const SizedBox(height: 10),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: <Widget>[
          OutlinedButton.icon(
            onPressed: _busy ? null : _refreshAddress,
            icon: const Icon(Icons.link, size: 17),
            label: Text(_busyKind == 'addr' ? '获取中…' : '获取最新网址'),
          ),
          OutlinedButton.icon(
            onPressed: _busy || !_configured ? null : _refreshQuota,
            icon: const Icon(Icons.sync, size: 17),
            label: const Text('刷新额度'),
          ),
        ],
      ),
      if (_configured && limit > 0) ...<Widget>[
        const SizedBox(height: 10),
        Row(
          children: <Widget>[
            Expanded(
              child: ClipRRect(
                borderRadius: BorderRadius.circular(999),
                child: LinearProgressIndicator(
                  value: (pct / 100).clamp(0.0, 1.0),
                  minHeight: 8,
                  backgroundColor: kLine,
                  color: kPrimary,
                ),
              ),
            ),
            const SizedBox(width: 10),
            Text(
              '已用 $used / $limit · 剩余 $remaining',
              style: TextStyle(fontSize: 12, color: kMuted),
            ),
          ],
        ),
      ] else
        Text(
          _configured ? '未获取到今日额度' : '登录后可查看下载额度',
          style: TextStyle(fontSize: 12, color: kMuted),
        ),
      if (_message.isNotEmpty) ...<Widget>[
        const SizedBox(height: 8),
        Text(
          _message,
          style: TextStyle(
            fontSize: 12,
            color: _messageOk ? kSuccess : kDanger,
            height: 1.4,
          ),
        ),
      ],
    ]);
  }

  Widget _pill(String text, bool on) {
    return Container(
      padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 4),
      decoration: BoxDecoration(
        color: on ? const Color(0xFFE4EFE2) : kPaper,
        borderRadius: BorderRadius.circular(999),
        border: Border.all(color: on ? kSuccess : kLine),
      ),
      child: Text(text,
          style: TextStyle(fontSize: 12, color: on ? kSuccess : kMuted)),
    );
  }

  Widget _accountCard() {
    return _card('账号登录', <Widget>[
      _inputField(_emailController, 'Z-Library 邮箱', hint: 'you@example.com'),
      const SizedBox(height: 8),
      _inputField(
        _passwordController,
        '密码',
        obscure: true,
        hint: _configured ? '重新登录时输入密码' : '请输入密码',
      ),
      const SizedBox(height: 8),
      Wrap(
        spacing: 8,
        runSpacing: 8,
        children: <Widget>[
          FilledButton.icon(
            onPressed: _busy ? null : _login,
            style: FilledButton.styleFrom(backgroundColor: kPrimary),
            icon: const Icon(Icons.login, size: 17),
            label: Text(_busyKind == 'login' ? '登录中…' : (_configured ? '重新登录' : '登录')),
          ),
          if (_configured)
            OutlinedButton.icon(
              onPressed: _busy ? null : _logout,
              icon: const Icon(Icons.logout, size: 17),
              label: Text(_busyKind == 'logout' ? '退出中…' : '退出登录'),
            ),
        ],
      ),
      const SizedBox(height: 6),
      Text(
        '密码只保存在本机加密存储中；刷新网址会依次探测可用入口。',
        style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
      ),
    ]);
  }

  Widget _searchCard() {
    final bool loggedIn = _configured;
    return _card('搜索与下载', <Widget>[
      Row(
        children: <Widget>[
          Expanded(
            child: TextField(
              controller: _keywordController,
              enabled: loggedIn,
              style: TextStyle(fontSize: 13, color: kInk),
              decoration: const InputDecoration(
                hintText: '输入书名 / 作者关键词',
                isDense: true,
                prefixIcon: Icon(Icons.search, size: 18),
              ),
              onSubmitted: loggedIn ? (_) => _search() : null,
            ),
          ),
          const SizedBox(width: 8),
          OutlinedButton(
            onPressed: !loggedIn || _searching || _downloading
                ? null
                : _search,
            child: Text(_searching ? '搜索中…' : '搜索'),
          ),
        ],
      ),
      if (!loggedIn)
        const Padding(
          padding: EdgeInsets.only(top: 8),
          child: Text('请先登录 Z-Library',
              style: TextStyle(fontSize: 12, color: kDanger, height: 1.4)),
        ),
      if (_searching)
        const Padding(
          padding: EdgeInsets.only(top: 8),
          child: LinearProgressIndicator(color: kPrimary),
        ),
      if (_searchError.isNotEmpty) ...<Widget>[
        const SizedBox(height: 8),
        Text(_searchError,
            style: const TextStyle(fontSize: 12, color: kDanger, height: 1.4)),
      ],
      if (_searched && !_searching && _searchError.isEmpty && _cards.isEmpty)
        Padding(
          padding: const EdgeInsets.only(top: 8),
          child: Text('没有找到相关书籍，换一个关键词试试。',
              style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
        ),
      if (_cards.isNotEmpty) ...<Widget>[
        const SizedBox(height: 10),
        ..._cards.asMap().entries.map(_cardRow),
        const SizedBox(height: 8),
        Row(
          children: <Widget>[
            Text('已选 ${_picked.length} 本',
                style: TextStyle(fontSize: 12, color: kMuted)),
            const Spacer(),
            FilledButton.icon(
              onPressed: !_configured || _downloading || _busy
                  ? null
                  : _downloadPicked,
              style: FilledButton.styleFrom(backgroundColor: kPrimary),
              icon: const Icon(Icons.download, size: 17),
              label: Text(_downloading ? '下载中…' : '下载所选'),
            ),
          ],
        ),
        if (_downloading)
          const Padding(
            padding: EdgeInsets.only(top: 8),
            child: LinearProgressIndicator(color: kPrimary),
          ),
      ],
    ]);
  }

  Widget _cardRow(MapEntry<int, Map<String, dynamic>> entry) {
    final int index = entry.key;
    final Map<String, dynamic> card = entry.value;
    final String title = _text(card['title']);
    final String author = _text(card['author']);
    return Container(
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.fromLTRB(10, 8, 12, 8),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: kLine),
      ),
      child: Row(
        children: <Widget>[
          Checkbox(
            value: _pickedAt(index),
            onChanged: _downloading ? null : (bool? value) => _togglePick(index, value ?? false),
            activeColor: kPrimary,
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(
                  title.isEmpty ? '未命名' : title,
                  style: TextStyle(fontSize: 13, color: kInk, fontWeight: FontWeight.w600),
                ),
                if (author.isNotEmpty)
                  Text(author, style: TextStyle(fontSize: 11, color: kMuted)),
                Text(
                  _cardSub(card),
                  style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                ),
              ],
            ),
          ),
        ],
      ),
    );
  }

  Widget _downloadResultsCard() {
    int okCount = 0;
    for (final Map<String, dynamic> r in _downloadResults) {
      if (r['ok'] == true) okCount += 1;
    }
    return _card('下载结果（成功 $okCount / ${_downloadResults.length}）', <Widget>[
      ..._downloadResults.map((Map<String, dynamic> r) {
        final bool ok = r['ok'] == true;
        final String title = _text(r['title']);
        final String detail = ok
            ? _text(r['file'])
            : _text(r['error']).isEmpty
                ? '下载失败'
                : _text(r['error']);
        final double seconds = _num(r['seconds']);
        final String sizeText = _fmtSize(r['size']);
        final String meta = [
          ok && seconds > 0 ? '${seconds.toStringAsFixed(1)} 秒' : '',
          ok && sizeText.isNotEmpty ? sizeText : '',
        ].where((String s) => s.isNotEmpty).join(' · ');
        return Container(
          margin: const EdgeInsets.only(bottom: 6),
          padding: const EdgeInsets.fromLTRB(10, 8, 10, 8),
          decoration: BoxDecoration(
            color: kPaper,
            borderRadius: BorderRadius.circular(10),
            border: Border.all(color: ok ? kSuccess : kLine),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Row(
                children: <Widget>[
                  Icon(ok ? Icons.check_circle_outline : Icons.error_outline,
                      size: 15, color: ok ? kSuccess : kDanger),
                  const SizedBox(width: 4),
                  Text(ok ? '成功' : '失败',
                      style: TextStyle(
                          fontSize: 12, color: ok ? kSuccess : kDanger)),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Text(
                      title.isEmpty ? '未命名' : title,
                      style: TextStyle(fontSize: 12.5, color: kInk, fontWeight: FontWeight.w600),
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 2),
              Text(
                detail,
                style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
              ),
              if (meta.isNotEmpty)
                Text(meta, style: TextStyle(fontSize: 11, color: kMuted)),
            ],
          ),
        );
      }),
    ]);
  }

  Widget _historyCard() {
    return _card('下载记录', <Widget>[
      OutlinedButton.icon(
        onPressed: _historyLoading ? null : _toggleHistory,
        icon: const Icon(Icons.history, size: 17),
        label: Text(_showHistory ? '收起记录' : '查看记录'),
      ),
      if (_showHistory) ...<Widget>[
        const SizedBox(height: 8),
        if (_historyLoading)
          const Center(child: CircularProgressIndicator(color: kPrimary)),
        if (_historyError.isNotEmpty)
          Text(_historyError,
              style: const TextStyle(fontSize: 12, color: kDanger, height: 1.4)),
        if (!_historyLoading && _history.isEmpty && _historyError.isEmpty)
          Text('还没有下载记录。',
              style: TextStyle(fontSize: 12, color: kMuted, height: 1.5)),
        if (!_historyLoading && _historyError.isEmpty)
          ..._history.map(_historyRow),
      ],
    ]);
  }

  Widget _historyRow(Map<String, dynamic> item) {
    final bool ok = item['ok'] == true;
    final String title = _text(item['title']);
    final String file = _text(item['file']);
    final String detail = ok
        ? (file.isEmpty ? '已下载' : file)
        : (_text(item['error']).isEmpty ? '失败' : _text(item['error']));
    final String time = _fmtTime(item['created_at']);
    return Container(
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.all(10),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: ok ? kLine : kDanger),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Row(
            children: <Widget>[
              Expanded(
                child: Text(
                  title.isEmpty ? '未命名' : title,
                  style: TextStyle(fontSize: 12.5, color: kInk, fontWeight: FontWeight.w600),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
              ),
              Text(
                ok ? '成功' : '失败',
                style: TextStyle(fontSize: 11, color: ok ? kSuccess : kDanger),
              ),
            ],
          ),
          const SizedBox(height: 2),
          Text(
            detail,
            style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
          ),
          if (time.isNotEmpty)
            Text(time, style: TextStyle(fontSize: 11, color: kMuted)),
        ],
      ),
    );
  }

  Widget _card(String title, List<Widget> children) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Container(
        padding: const EdgeInsets.fromLTRB(14, 12, 14, 8),
        decoration: BoxDecoration(
          color: kCard,
          borderRadius: BorderRadius.circular(16),
          border: Border.all(color: kLine),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(title,
                style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
            const SizedBox(height: 6),
            ...children,
          ],
        ),
      ),
    );
  }

  Widget _inputField(
    TextEditingController controller,
    String label, {
    String? hint,
    bool obscure = false,
  }) {
    return TextField(
      controller: controller,
      obscureText: obscure,
      enabled: !_busy,
      style: TextStyle(fontSize: 13, color: kInk),
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        labelStyle: TextStyle(fontSize: 13, color: kMuted),
        hintStyle: TextStyle(fontSize: 12, color: kMuted),
        // 不用 isDense：紧凑模式下浮动标签会压到输入框边框上（文字超出文本框）。
        contentPadding:
            const EdgeInsets.fromLTRB(12, 16, 12, 12),
        border: OutlineInputBorder(borderRadius: BorderRadius.circular(10)),
        enabledBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(10),
          borderSide: BorderSide(color: kLine),
        ),
        focusedBorder: OutlineInputBorder(
          borderRadius: BorderRadius.circular(10),
          borderSide: const BorderSide(color: kPrimary),
        ),
      ),
    );
  }

  Widget _errorBox(String message) {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: Container(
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
              child: Text(message,
                  style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
            ),
          ],
        ),
      ),
    );
  }
}