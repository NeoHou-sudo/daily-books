import 'dart:async';

import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import '../widgets/download_queue_sheet.dart';
import '../widgets/download_wait.dart';

/// Z-Library：登录 / 退出、获取最新网址、授权与隐私、搜索与下载、下载记录。
///
/// 所有网络请求都在 Rust 引擎里完成；引擎不可用时只显示提示，不抛异常。
class ZlibraryScreen extends StatefulWidget {
  const ZlibraryScreen({super.key, this.bridge, this.onLoggedIn});

  final NativeBridge? bridge;

  /// 登录成功后回调（推荐页据此自动重拉）。
  final VoidCallback? onLoggedIn;

  @override
  State<ZlibraryScreen> createState() => _ZlibraryScreenState();
}

/// 设置开关：显示名 → 设置键 → 默认值。
///
/// v3.4 起「隐藏 18+ 内容」已下线（词表不展示、推荐/搜索不再按它过滤），
/// `zlib_hide_cbz` 继续生效。
const List<(String, String, bool)> kPrivacySwitches = <(String, String, bool)>[
  ('读取我的书库', 'zlib_allow_library', true),
  ('读取下载历史', 'zlib_allow_downloads', true),
  ('记录搜索关键词', 'zlib_record_search', false),
  ('隐藏 CBZ 漫画', 'zlib_hide_cbz', false),
];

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

  /// 下载中显示的一行进度（「正在下载《书名》· 第 2 / 5 本」）；没有任务时为空。
  String _downloadProgress = '';
  List<Map<String, dynamic>> _downloadResults =
      const <Map<String, dynamic>>[];

  bool _showHistory = false;
  List<Map<String, dynamic>> _history = const <Map<String, dynamic>>[];
  bool _historyLoading = false;
  String _historyError = '';

  /// v3.11 AC3：下载队列卡片上的计数（运行中 / 排队中）。
  int _queueRunning = 0;
  int _queueQueued = 0;

  /// 授权与隐私开关当前值（键 → 值）；没读到设置时取契约默认值。
  final Map<String, bool> _privacy = <String, bool>{};
  List<String> _recentSearch = const <String>[];

  /// 搜索时被过滤掉的本数（CBZ 开关仍生效）。
  int _hiddenCount = 0;

  NativeBridge? get _bridge {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available) return null;
    return bridge;
  }

  @override
  void initState() {
    super.initState();
    _privacy.addAll(<String, bool>{
      for (final (String _, String key, bool def) in kPrivacySwitches) key: def,
    });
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
    await _loadPrivacy();
    await _loadQueueSummary();
  }

  /// v3.11 AC3：读下载队列的计数（运行中 / 排队中），失败保持旧值。
  Future<void> _loadQueueSummary() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('download.queue');
      if (!mounted || res['ok'] != true) return;
      setState(() {
        _queueRunning = (res['running'] is List) ? (res['running'] as List).length : 0;
        _queueQueued = (res['queued'] is List) ? (res['queued'] as List).length : 0;
      });
    } catch (_) {
      // 队列取不到不影响 Z-Library 页。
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

  // ------------------------------------------------------ 授权与隐私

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

  /// 读五个开关的当前值（缺省用契约默认值），并刷新「最近搜索」。
  Future<void> _loadPrivacy() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('settings.get');
      final Object? raw = res['ok'] == true ? res['settings'] : null;
      final Map<String, dynamic> settings =
          raw is Map ? Map<String, dynamic>.from(raw) : <String, dynamic>{};
      final Map<String, bool> next = <String, bool>{
        for (final (String _, String key, bool def) in kPrivacySwitches)
          key: _boolOf(settings[key], def),
      };
      if (mounted) setState(() => _privacy.addAll(next));
    } catch (_) {
      // 取不到设置时保持契约默认值。
    }
    await _loadRecentSearch();
  }

  bool _boolOf(Object? raw, bool fallback) {
    if (raw is bool) return raw;
    if (raw is num) return raw != 0;
    if (raw is String) {
      final String v = raw.trim().toLowerCase();
      if (v == 'true' || v == '1') return true;
      if (v == 'false' || v == '0') return false;
    }
    return fallback;
  }

  /// 「记录搜索关键词」打开且引擎支持时，显示可点的最近搜索。
  Future<void> _loadRecentSearch() async {
    if (!(_privacy['zlib_record_search'] ?? false)) {
      if (mounted && _recentSearch.isNotEmpty) setState(() => _recentSearch = const <String>[]);
      return;
    }
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      final Map<String, dynamic> res = await bridge.call('zlib.search_history');
      final Object? raw = res['ok'] == true ? res['items'] : null;
      if (raw is! List) return;
      final List<String> words = <String>[
        for (final Object? item in raw)
          if (item is String) item
          else if (item is Map) '${item['keyword'] ?? item['title'] ?? ''}',
      ].where((String w) => w.trim().isNotEmpty).toList();
      if (mounted && words.isNotEmpty) setState(() => _recentSearch = words);
    } catch (_) {
      // 老引擎没有 search_history：跳过「最近搜索」这一行。
    }
  }

  Future<void> _setPrivacy(String key, bool value) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final bool previous = _privacy[key] ?? false;
    setState(() => _privacy[key] = value);
    try {
      final Map<String, dynamic> res = await bridge.call(
        'settings.update',
        <String, dynamic>{key: value},
      );
      if (!mounted) return;
      if (res['ok'] != true) {
        setState(() => _privacy[key] = previous);
        _notify('${_privacyTitleOf(key)}：${res['error'] ?? '设置没保存下来'}');
        return;
      }
      _showSnack('${_privacyTitleOf(key)}：已${value ? '开启' : '关闭'}');
      if (key == 'zlib_record_search') await _loadRecentSearch();
    } catch (_) {
      if (mounted) setState(() => _privacy[key] = previous);
    }
  }

  String _privacyTitleOf(String key) {
    for (final (String title, String k, bool _) in kPrivacySwitches) {
      if (k == key) return title;
    }
    return key;
  }

  /// 「清除已保存的历史」二次确认：勾选项 → `privacy.clear_history`。
  Future<void> _clearHistory() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      _showSnack('需要本机引擎');
      return;
    }
    final Map<String, bool> picked = <String, bool>{
      'downloads': true,
      'booklists': true,
      'search': true,
      'reading_sessions': false,
    };
    final bool? ok = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) => StatefulBuilder(
        builder: (BuildContext dialogContext, StateSetter rebuild) => AlertDialog(
          title: const Text('清除已保存的历史'),
          content: SizedBox(
            width: double.maxFinite,
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(
                  '只删下面的记录，已下载的文件、书架和阅读进度不受影响。',
                  style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.5),
                ),
                const SizedBox(height: 10),
                _clearCheckbox('下载记录', 'downloads', picked, rebuild),
                _clearCheckbox('每日书单', 'booklists', picked, rebuild),
                _clearCheckbox('搜索记录', 'search', picked, rebuild),
                _clearCheckbox(
                  '同时清空阅读生涯统计（时长、字数、连续天数会归零，不可恢复）',
                  'reading_sessions',
                  picked,
                  rebuild,
                ),
              ],
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(false),
              child: const Text('取消'),
            ),
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(true),
              style: TextButton.styleFrom(foregroundColor: kDanger),
              child: const Text('清除'),
            ),
          ],
        ),
      ),
    );
    if (ok != true || !mounted) return;
    final List<String> targets = <String>[
      for (final MapEntry<String, bool> e in picked.entries)
        if (e.value) e.key,
    ];
    if (targets.isEmpty) {
      // 空选不给调接口：原因同时写进提示条（SnackBar 会自己消失）。
      if (mounted) setState(() => _message = '请至少勾选一项要清除的内容');
      _showSnack('请至少勾选一项要清除的内容');
      return;
    }
    final Map<String, dynamic> res = await bridge.call(
      'privacy.clear_history',
      <String, dynamic>{'targets': targets},
    );
    if (!mounted) return;
    if (res['ok'] != true) {
      _notify('${res['error'] ?? '清除失败'}');
      return;
    }
    final Object? raw = res['removed'];
    final Map<String, dynamic> removed =
        raw is Map ? Map<String, dynamic>.from(raw) : <String, dynamic>{};
    final int total = removed.values
        .whereType<num>()
        .fold(0, (int sum, num v) => sum + v.toInt());
    _showSnack('已清除：下载记录 ${_num(removed['downloads']).round()} 条、'
        '每日书单 ${_num(removed['booklists']).round()} 条、'
        '搜索记录 ${_num(removed['search']).round()} 条、'
        '阅读记录 ${_num(removed['reading_sessions']).round()} 条（共 $total 条）');
    await _loadRecentSearch();
  }

  Widget _clearCheckbox(
    String label,
    String key,
    Map<String, bool> picked,
    StateSetter rebuild,
  ) {
    return CheckboxListTile(
      dense: true,
      controlAffinity: ListTileControlAffinity.leading,
      title: Text(label,
          style: TextStyle(fontSize: 12.5, color: kInk, height: 1.5)),
      value: picked[key] ?? false,
      activeColor: kPrimary,
      onChanged: (bool? value) =>
          rebuild(() => picked[key] = value ?? false),
    );
  }

  // ------------------------------------------------------------ 首次同步弹窗

  /// 首次登录成功后：弹窗显示同步进度，完成后自动关闭并通知推荐页刷新。
  Future<void> _runFirstSync() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    bool syncDone = true;
    try {
      final Map<String, dynamic> res = await bridge.call('settings.get');
      final Object? raw = res['ok'] == true ? res['settings'] : null;
      if (raw is Map) {
        syncDone = _boolOf(Map<String, dynamic>.from(raw)['zlib_sync_done'], false);
      }
    } catch (_) {
      // 读不到设置时不弹窗，直接同步。
    }
    if (syncDone) return;
    await _showSyncDialog(bridge);
  }

  Future<void> _showSyncDialog(NativeBridge bridge) async {
    await showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (BuildContext dialogContext) => _SyncProgressDialog(
        bridge: bridge,
        onDone: () {
          Navigator.of(dialogContext).pop();
          if (mounted) widget.onLoggedIn?.call();
        },
      ),
    );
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
    // 首次登录：弹窗同步一次 Z-Library 数据（书库 / 下载历史 / 公开推荐）。
    await _runFirstSync();
  }

  Future<void> _logout() async {
    if (_busy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final bool? confirmed = await _confirm(
      '退出 Z-Library',
      '退出后会清除 Z-Library 推荐数据（书库快照、下载历史快照、搜索记录）；'
      '书架、阅读进度和已下载文件不受影响。',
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
      // 被 CBZ 过滤掉的本数（可能不出现，按 0 处理）。
      final Object? hidden = res['hidden'];
      _hiddenCount = hidden is num ? hidden.toInt() : 0;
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
    final List<String> valid = <String>[];
    final List<Map<String, dynamic>> items = <Map<String, dynamic>>[];
    for (int i = 0; i < _cards.length; i++) {
      if (!_picked.contains(i)) continue;
      final Map<String, dynamic> card = _cards[i];
      final String title = _text(card['title']).trim();
      if (title.isEmpty) continue;
      valid.add(title);
      items.add(<String, dynamic>{
        'title': title,
        'author': _text(card['author']).trim(),
        'cover': _text(card['cover']).trim(),
        'format': _text(card['extension']).trim(),
      });
    }
    if (valid.isEmpty) {
      _showSnack('请先勾选要下载的书');
      return;
    }
    setState(() {
      _downloading = true;
      _downloadProgress = '';
      _downloadResults = const <Map<String, dynamic>>[];
    });
    try {
      // 带封面 / 作者 / 格式，`auto_shelve: true`：成功后引擎自己写书架（AC8）。
      final Map<String, dynamic> res = await bridge.call(
        'download.run',
        <String, dynamic>{
          'items': items,
          'auto_shelve': true,
          'status': 'want',
        },
      );
      if (!mounted) return;
      if (res['ok'] != true) {
        setState(() => _searchError = '${res['error'] ?? '下载失败'}');
        return;
      }
      final String jobId = '${res['job_id'] ?? ''}';
      if (jobId.isEmpty) {
        setState(() => _searchError = '下载失败：引擎没有返回下载任务号');
        return;
      }
      final DownloadJobStatus job = await waitDownloadJob(
        bridge,
        jobId: jobId,
        title: valid.first,
        onTick: (DownloadJobStatus status, String _) {
          if (!mounted) return;
          final String name = status.current.isNotEmpty
              ? status.current
              : valid.first;
          setState(() => _downloadProgress =
              downloadProgressLine(name, status.done, status.total));
        },
        isCancelled: () => !mounted,
      );
      if (!mounted || job.state == 'cancelled') return;
      if (job.state == 'timeout') {
        setState(() => _searchError = '下载超时，请稍后在 Z-Library 页面查看');
        return;
      }
      setState(() {
        _downloadResults = job.results;
        if (job.state == 'failed' && job.results.isEmpty) {
          _searchError = job.error ?? '下载失败';
        }
      });
      // 下载完成后刷新页面上的「已用 / 剩余」额度（AC7）。
      await _refreshQuota();
    } catch (e) {
      if (mounted) setState(() => _searchError = '下载出错：$e');
    } finally {
      if (mounted) {
        setState(() {
          _downloading = false;
          _downloadProgress = '';
        });
      }
    }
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
    setState(() {
      _message = message;
      _messageOk = true;
    });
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
          // v3.11 AC3：下载队列入口（账号卡下方、下载记录上方）。
          _queueCard(),
          _privacyCard(),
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
      // v3.11 AC5：登录按钮旁的注册入口（用系统浏览器打开 Z-Library 注册页）。
      Align(
        alignment: Alignment.centerLeft,
        child: TextButton(
          onPressed: _busy ? null : _openRegistration,
          style: TextButton.styleFrom(
            padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
            minimumSize: const Size(0, 32),
          ),
          child: Text(
            _configured ? '注册新账号' : '没有账号？去 Z-Library 注册',
            style: TextStyle(fontSize: 12.5, color: kPrimary),
          ),
        ),
      ),
      const SizedBox(height: 6),
      Text(
        '密码只保存在本机加密存储中；刷新网址会依次探测可用入口。',
        style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
      ),
    ]);
  }

  /// v3.11 AC5：用系统浏览器打开 `${当前 Z-Library 地址}/registration`。
  ///
  /// 地址为空时用默认 `https://z-lib.by/registration`；打不开时提示。
  Future<void> _openRegistration() async {
    final String base = _address.trim().replaceAll(RegExp(r'/+$'), '');
    final String url = base.isEmpty
        ? 'https://z-lib.by/registration'
        : '$base/registration';
    final bool ok = await launchUrl(
      Uri.parse(url),
      mode: LaunchMode.externalApplication,
    );
    if (!ok) _showSnack('没有可用的浏览器');
  }

  /// v3.11 AC3：下载队列卡片（显示运行中 / 排队中计数），点开队列面板。
  Widget _queueCard() {
    final String summary;
    if (_queueRunning > 0 || _queueQueued > 0) {
      final List<String> parts = <String>[];
      if (_queueRunning > 0) parts.add('下载中 $_queueRunning');
      if (_queueQueued > 0) parts.add('排队 $_queueQueued');
      summary = parts.join(' · ');
    } else {
      summary = '队列为空';
    }
    return _card('下载队列', <Widget>[
      InkWell(
        borderRadius: BorderRadius.circular(8),
        onTap: _openQueue,
        child: Padding(
          padding: const EdgeInsets.symmetric(vertical: 2),
          child: Row(
            children: <Widget>[
              Icon(Icons.queue_music, size: 18, color: kPrimary),
              const SizedBox(width: 8),
              Expanded(
                child: Text(
                  summary,
                  style: TextStyle(fontSize: 13, color: kInk),
                ),
              ),
              Icon(Icons.chevron_right, size: 18, color: kMuted),
            ],
          ),
        ),
      ),
    ]);
  }

  void _openQueue() {
    showDownloadQueueSheet(context, _bridge);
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
      if (_searched && !_searching && _hiddenCount > 0)
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Text('已隐藏 $_hiddenCount 本（CBZ）',
              style: TextStyle(fontSize: 11, color: kMuted, height: 1.4)),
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
        if (_downloading) ...<Widget>[
          const Padding(
            padding: EdgeInsets.only(top: 8),
            child: LinearProgressIndicator(color: kPrimary),
          ),
          if (_downloadProgress.isNotEmpty)
            Padding(
              padding: const EdgeInsets.only(top: 6),
              child: Text(
                _downloadProgress,
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.4),
              ),
            ),
        ],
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

  Widget _privacyCard() {
    return _card('授权与隐私', <Widget>[
      for (final (String title, String key, bool _) in kPrivacySwitches)
        Material(
          // 卡片自带背景：ListTile 需要自己的 Material 才能画出墨迹。
          color: Colors.transparent,
          child: SwitchListTile(
            dense: true,
            contentPadding: EdgeInsets.zero,
            title: Text(title,
                style: TextStyle(fontSize: 13, color: kInk)),
            value: _privacy[key] ?? false,
            activeColor: kPrimary,
            onChanged: (bool value) => _setPrivacy(key, value),
          ),
        ),
      Text(
        'CBZ 开关只对有格式信息的来源生效（Z-Library 公开推荐没有格式信息）。',
        style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
      ),
      if (_recentSearch.isNotEmpty) ...<Widget>[
        const SizedBox(height: 8),
        Text('最近搜索', style: TextStyle(fontSize: 11, color: kMuted)),
        const SizedBox(height: 4),
        Wrap(
          spacing: 8,
          runSpacing: 6,
          children: <Widget>[
            for (final String word in _recentSearch)
              ActionChip(
                label: Text(word, style: const TextStyle(fontSize: 12)),
                onPressed: () {
                  _keywordController.text = word;
                  _search();
                },
              ),
          ],
        ),
      ],
      const SizedBox(height: 8),
      OutlinedButton.icon(
        onPressed: _busy ? null : _clearHistory,
        icon: const Icon(Icons.delete_sweep_outlined, size: 17),
        label: const Text('清除已保存的历史'),
      ),
    ]);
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
/// 首次登录后的同步进度弹窗：不可点外面关掉，成功后自动关闭。
class _SyncProgressDialog extends StatefulWidget {
  const _SyncProgressDialog({
    required this.bridge,
    required this.onDone,
  });

  final NativeBridge bridge;

  /// 同步结束（成功）时调用。
  final VoidCallback onDone;

  @override
  State<_SyncProgressDialog> createState() => _SyncProgressDialogState();
}

class _SyncProgressDialogState extends State<_SyncProgressDialog> {
  static const Duration _tick = Duration(milliseconds: 800);

  String _step = '正在获取 Z-Library 网址，请稍后…';
  String _failure = '';
  bool _failed = false;
  Timer? _timer;

  @override
  void initState() {
    super.initState();
    _start();
  }

  @override
  void dispose() {
    _stopTimer();
    super.dispose();
  }

  void _stopTimer() {
    _timer?.cancel();
    _timer = null;
  }

  void _start() {
    _stopTimer();
    widget.bridge
        .call('zlib.sync', <String, dynamic>{'trigger': 'login', 'force': true})
        .catchError(
            (Object _) => <String, dynamic>{'ok': false, 'error': '同步失败'});
    _timer = Timer.periodic(_tick, (_) => _poll());
    _poll();
  }

  Future<void> _poll() async {
    final Map<String, dynamic> res = await widget.bridge
        .call('zlib.sync_status')
        .catchError((Object _) => <String, dynamic>{'ok': false});
    if (!mounted) return;
    if (res['ok'] != true) return;
    final bool syncing = res['syncing'] == true;
    final String step = '${res['step'] ?? ''}'.trim();
    final Object? failed = res['failed'];
    final List<String> failedText = failed is List
        ? failed.whereType<String>().toList()
        : <String>[];
    final Object? counts = res['counts'];
    final Map<String, dynamic> countMap = counts is Map
        ? Map<String, dynamic>.from(counts)
        : <String, dynamic>{};
    setState(() {
      if (step.isNotEmpty) _step = step;
    });
    if (syncing) return;
    if (failedText.isEmpty) {
      _stopTimer();
      final int library = countMap['library'] is num
          ? (countMap['library'] as num).toInt()
          : 0;
      final int downloads = countMap['downloads'] is num
          ? (countMap['downloads'] as num).toInt()
          : 0;
      _showResult(library, downloads);
      return;
    }
    _stopTimer();
    setState(() {
      _failed = true;
      _failure = failedText.join('；');
    });
  }

  void _showResult(int library, int downloads) {
    _stopTimer();
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(
      SnackBar(content: Text('已同步：书库 $library 本 · 下载记录 $downloads 条')),
    );
    widget.onDone();
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: const Text('Z-Library 网址获取中，请稍后'),
      content: SizedBox(
        width: double.maxFinite,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            const SizedBox(height: 4),
            Center(
              child: const CircularProgressIndicator(color: kPrimary),
            ),
            const SizedBox(height: 14),
            Text(
              _failure.isEmpty ? _step : _failure,
              textAlign: TextAlign.center,
              style: TextStyle(
                  fontSize: 12.5,
                  color: _failure.isEmpty ? kMuted : kDanger,
                  height: 1.5),
            ),
          ],
        ),
      ),
      actions: _failed
          ? <Widget>[
              TextButton(
                onPressed: () {
                  Navigator.of(context).pop();
                  widget.onDone();
                },
                child: const Text('稍后'),
              ),
              TextButton(
                onPressed: () {
                  // 重新发起一次同步（不关弹窗），直到成功或用户点「稍后」。
                  setState(() {
                    _failed = false;
                    _failure = '';
                    _step = '正在获取 Z-Library 网址，请稍后…';
                  });
                  _start();
                },
                child: const Text('重试'),
              ),
            ]
          : <Widget>[],
    );
  }
}
