import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/gateway.dart';
import '../local/local_client.dart';
import '../rust/native_bridge.dart';
import '../theme/app_prefs.dart';
import '../theme/app_theme.dart';

/// 设置：本机数据导入、每日推荐本数 / 探索比例、口味模型管理，
/// 以及 v3 新增的听书 TTS、WebDAV 备份、本地备份。
///
/// 安卓端完全离线运行，数据保存在 App 私有目录，不需要后端服务。
/// 旧功能走 [BooksGateway]（本地引擎），v3 新功能走 [NativeBridge]（Rust 引擎）；
/// Rust 引擎不可用时只在新分区显示提示，旧功能不受影响。
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.client,
    this.bridge,
    this.onLoggedOut = _noop,
    this.onOpenCatalog,
    this.onOpenSources,
  });

  final BooksGateway client;
  final NativeBridge? bridge;
  final VoidCallback onLoggedOut;

  /// 二级入口：线上书库 / 书源管理（由主壳 push 现有页面）。
  final VoidCallback? onOpenCatalog;
  final VoidCallback? onOpenSources;

  static void _noop() {}

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  int _bookCount = 10;
  int _savedBookCount = 10;
  double _explore = 0.2;
  double _savedExplore = 0.2;
  bool _loading = true;
  bool _saving = false;
  bool _importing = false;
  String _error = '';
  Map<String, dynamic> _info = const <String, dynamic>{};
  Map<String, dynamic> _bias = const <String, dynamic>{};

  // ---- v3: 听书 TTS
  bool _ttsEnabled = false;
  double _ttsRate = 180;
  bool _ttsAutoNext = true;
  bool _ttsSaving = false;

  // ---- v3: WebDAV
  final TextEditingController _webdavUrlController = TextEditingController();
  final TextEditingController _webdavUserController = TextEditingController();
  final TextEditingController _webdavPassController = TextEditingController();
  final TextEditingController _webdavDirController =
      TextEditingController(text: '/daily-books/');
  bool _webdavAutoSync = false;
  bool _webdavHasPassword = false;
  bool _webdavBusy = false;
  String _webdavStatus = '';
  bool _webdavStatusOk = true;

  // ---- v3: 本地备份
  List<Map<String, dynamic>> _backups = const <Map<String, dynamic>>[];
  bool _backupBusy = false;

  LocalClient? get _local => widget.client is LocalClient ? widget.client as LocalClient : null;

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
    _webdavUrlController.dispose();
    _webdavUserController.dispose();
    _webdavPassController.dispose();
    _webdavDirController.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    setState(() {
      _loading = true;
      _error = '';
    });
    try {
      final Map<String, dynamic> settings = await widget.client.settings();
      final LocalClient? local = _local;
      final Map<String, dynamic> info = local == null
          ? const <String, dynamic>{}
          : Map<String, dynamic>.of(local.engineInfo);
      final Map<String, dynamic> bias = local == null
          ? const <String, dynamic>{}
          : Map<String, dynamic>.of(local.biasInfo);
      if (!mounted) return;
      setState(() {
        final Object? count = settings['book_count'];
        if (count is num) {
          _bookCount = count.toInt().clamp(1, 50);
          _savedBookCount = _bookCount;
        }
        final Object? explore = settings['explore_ratio'];
        if (explore is num) {
          _explore = explore.toDouble().clamp(0.0, 0.5).toDouble();
          _savedExplore = _explore;
        }
        _info = info;
        _bias = bias;
        _loading = false;
      });
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _error = '$error';
        _loading = false;
      });
    }
    await _loadEngine();
  }

  /// 从 Rust 引擎加载 v3 设置、WebDAV 配置和本地备份列表。
  Future<void> _loadEngine() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    try {
      Map<String, dynamic>? engineSettings;
      final Map<String, dynamic> sRes = await bridge.call('settings.get');
      if (!mounted) return;
      if (sRes['ok'] == true && sRes['settings'] is Map) {
        final Map<String, dynamic> s =
            Map<String, dynamic>.from(sRes['settings'] as Map);
        engineSettings = s;
        final Object? rate = s['tts_rate'];
        setState(() {
          _ttsEnabled = s['tts_enabled'] == true;
          _ttsRate = rate is num ? rate.toDouble().clamp(80.0, 400.0).toDouble() : 180.0;
          _ttsAutoNext = s['tts_auto_next'] != false;
        });
      }

      final Map<String, dynamic> wRes = await bridge.call('backup.webdav.get');
      if (!mounted) return;
      if (wRes['ok'] == true && wRes['config'] is Map) {
        final Map<String, dynamic> c =
            Map<String, dynamic>.from(wRes['config'] as Map);
        setState(() {
          _webdavUrlController.text = '${c['url'] ?? ''}';
          _webdavUserController.text = '${c['username'] ?? ''}';
          final String dir = '${c['dir'] ?? ''}';
          _webdavDirController.text = dir.isEmpty ? '/daily-books/' : dir;
          _webdavHasPassword = c['has_password'] == true;
          _webdavAutoSync = c['auto_sync'] == true;
          _webdavPassController.clear();
        });
      } else if (engineSettings != null) {
        // 兜底：backup.webdav.get 不可用时，从普通设置项里读取。
        final Map<String, dynamic> s = engineSettings;
        setState(() {
          _webdavUrlController.text = '${s['webdav_url'] ?? ''}';
          _webdavUserController.text = '${s['webdav_username'] ?? ''}';
          final String dir = '${s['webdav_dir'] ?? ''}';
          _webdavDirController.text = dir.isEmpty ? '/daily-books/' : dir;
          _webdavAutoSync = s['webdav_auto_sync'] == true;
        });
      }

      await _fetchBackups();
    } catch (_) {
      // 引擎数据加载失败不影响旧设置项；具体操作时会提示错误。
    }
  }

  Future<void> _fetchBackups() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final Map<String, dynamic> res = await bridge.call('backup.local.list');
    if (!mounted) return;
    if (res['ok'] == true && res['files'] is List) {
      final List<Map<String, dynamic>> files = (res['files'] as List)
          .whereType<Map>()
          .map((Map e) => Map<String, dynamic>.from(e))
          .toList();
      files.sort((Map<String, dynamic> a, Map<String, dynamic> b) =>
          _numOf(b['created_at']).compareTo(_numOf(a['created_at'])));
      setState(() => _backups = files);
    }
  }

  Future<void> _save() async {
    setState(() => _saving = true);
    try {
      await widget.client.updateSettings(<String, dynamic>{
        'book_count': _bookCount,
        'explore_ratio': _explore,
      });
      if (!mounted) return;
      setState(() {
        _savedBookCount = _bookCount;
        _savedExplore = _explore;
        _saving = false;
      });
      _showSnack('已保存：每天 $_bookCount 本，探索比例 ${(_explore * 100).round()}%');
    } catch (error) {
      if (!mounted) return;
      setState(() => _saving = false);
      _showSnack('保存失败：$error');
    }
  }

  Future<void> _importFromFile() async {
    final LocalClient? local = _local;
    if (local == null) return;
    setState(() => _importing = true);
    try {
      const XTypeGroup group = XTypeGroup(label: 'JSON', extensions: <String>['json']);
      final XFile? file = await openFile(acceptedTypeGroups: <XTypeGroup>[group]);
      if (file == null) {
        if (mounted) setState(() => _importing = false);
        return;
      }
      final String text = await file.readAsString();
      await _importText(local, text);
    } catch (error) {
      if (!mounted) return;
      setState(() => _importing = false);
      _showSnack('导入失败：$error');
    }
  }

  Future<void> _importFromClipboard() async {
    final LocalClient? local = _local;
    if (local == null) return;
    final ClipboardData? data = await Clipboard.getData('text/plain');
    final String text = data?.text ?? '';
    if (text.trim().isEmpty) {
      _showSnack('剪贴板里没有文本');
      return;
    }
    setState(() => _importing = true);
    try {
      await _importText(local, text);
    } catch (error) {
      if (!mounted) return;
      setState(() => _importing = false);
      _showSnack('导入失败：$error');
    }
  }

  Future<void> _importText(LocalClient local, String text) async {
    final Map<String, dynamic> summary = await local.importBundleText(text);
    if (!mounted) return;
    setState(() => _importing = false);
    _showSnack('已导入：书库 ${summary['catalog'] ?? 0} 本 · 豆瓣 ${summary['douban_pool'] ?? 0} 条 · 反馈 ${summary['feedback'] ?? 0} 条');
    await _load();
  }

  Future<void> _resetTaste() async {
    final LocalClient? local = _local;
    if (local == null) return;
    final bool? confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: const Text('重置口味学习'),
        content: const Text('会清空所有标签的喜欢/不喜欢记录，反馈列表保留。确定吗？'),
        actions: <Widget>[
          TextButton(onPressed: () => Navigator.of(dialogContext).pop(false), child: const Text('取消')),
          TextButton(onPressed: () => Navigator.of(dialogContext).pop(true), child: const Text('重置')),
        ],
      ),
    );
    if (confirmed != true) return;
    await local.resetTaste();
    _showSnack('口味学习已重置');
    await _load();
  }

  // ------------------------------------------------------------ 听书 TTS

  Future<void> _saveTts() async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    setState(() => _ttsSaving = true);
    final Map<String, dynamic> res = await bridge.call('settings.update', <String, dynamic>{
      'tts_enabled': _ttsEnabled,
      'tts_rate': _ttsRate,
      'tts_auto_next': _ttsAutoNext,
    });
    if (!mounted) return;
    setState(() => _ttsSaving = false);
    if (res['ok'] != true) {
      _showSnack('听书设置保存失败：${res['error'] ?? '未知错误'}');
    }
  }

  // ------------------------------------------------------------ WebDAV 备份

  Future<bool> _saveWebdav({bool silent = false}) async {
    final NativeBridge? bridge = _bridge;
    if (bridge == null) {
      if (!silent) _showSnack('需要 Rust 引擎');
      return false;
    }
    final String url = _webdavUrlController.text.trim();
    if (url.isEmpty) {
      if (!silent) _showSnack('请先填写 WebDAV 地址');
      return false;
    }
    final String dir = _webdavDirController.text.trim();
    final Map<String, dynamic> params = <String, dynamic>{
      'url': url,
      'username': _webdavUserController.text.trim(),
      'dir': dir.isEmpty ? '/daily-books/' : dir,
      'auto_sync': _webdavAutoSync,
    };
    final String password = _webdavPassController.text;
    if (password.isNotEmpty) {
      params['password'] = password;
    }
    final Map<String, dynamic> res = await bridge.call('backup.webdav.set', params);
    if (!mounted) return false;
    if (res['ok'] == true) {
      setState(() {
        if (password.isNotEmpty) {
          _webdavHasPassword = true;
          _webdavPassController.clear();
        }
        if (!silent) {
          _webdavStatus = 'WebDAV 配置已保存';
          _webdavStatusOk = true;
        }
      });
      if (!silent) _showSnack('WebDAV 配置已保存');
      return true;
    }
    final String message = '${res['error'] ?? '保存失败'}';
    setState(() {
      _webdavStatus = '保存失败：$message';
      _webdavStatusOk = false;
    });
    if (!silent) _showSnack('保存失败：$message');
    return false;
  }

  Future<void> _testWebdav() async {
    if (_webdavBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (_webdavUrlController.text.trim().isEmpty) {
      _showSnack('请先填写 WebDAV 地址');
      return;
    }
    setState(() => _webdavBusy = true);
    final bool saved = await _saveWebdav(silent: true);
    if (!mounted) return;
    if (!saved) {
      setState(() => _webdavBusy = false);
      if (_webdavStatus.isNotEmpty) _showSnack(_webdavStatus);
      return;
    }
    final Map<String, dynamic> res = await bridge.call('backup.webdav.test');
    if (!mounted) return;
    setState(() {
      _webdavBusy = false;
      if (res['ok'] == true) {
        _webdavStatus = '${res['message'] ?? '连接成功'}';
        _webdavStatusOk = true;
      } else {
        _webdavStatus = '测试失败：${res['error'] ?? '未知错误'}';
        _webdavStatusOk = false;
      }
    });
    _showSnack(_webdavStatus);
  }

  Future<void> _uploadWebdav() async {
    if (_webdavBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    if (_webdavUrlController.text.trim().isEmpty) {
      _showSnack('请先填写 WebDAV 地址');
      return;
    }
    setState(() => _webdavBusy = true);
    final bool saved = await _saveWebdav(silent: true);
    if (!mounted) return;
    if (!saved) {
      setState(() => _webdavBusy = false);
      if (_webdavStatus.isNotEmpty) _showSnack(_webdavStatus);
      return;
    }
    final Map<String, dynamic> res =
        await bridge.call('backup.webdav.upload', <String, dynamic>{'manual': true});
    if (!mounted) return;
    setState(() {
      _webdavBusy = false;
      if (res['ok'] == true) {
        final String remote = '${res['remote_path'] ?? ''}';
        _webdavStatus = remote.isEmpty ? '已上传到云端' : '已上传到云端：$remote';
        _webdavStatusOk = true;
      } else {
        _webdavStatus = '上传失败：${res['error'] ?? '未知错误'}';
        _webdavStatusOk = false;
      }
    });
    _showSnack(_webdavStatus);
    if (res['ok'] == true) {
      await _fetchBackups();
    }
  }

  Future<void> _restoreWebdav() async {
    if (_webdavBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final bool confirmed = await _confirm(
      '从云端恢复',
      '会从 WebDAV 下载最近一份备份并导入本机，当前数据可能被覆盖。确定继续吗？',
      '恢复',
    );
    if (!confirmed || !mounted) return;
    setState(() {
      _webdavBusy = true;
      _webdavStatus = '';
    });
    final Map<String, dynamic> res = await bridge.call('backup.webdav.download');
    if (!mounted) return;
    setState(() {
      _webdavBusy = false;
      if (res['ok'] == true) {
        final Object? file = res['file'];
        String name = '';
        if (file is Map) {
          final Map<String, dynamic> fm = Map<String, dynamic>.from(file);
          name = '${fm['name'] ?? _fileNameOf(fm)}';
        }
        _webdavStatus = name.isEmpty ? '已从云端恢复' : '已从云端恢复：$name';
        _webdavStatusOk = true;
      } else {
        _webdavStatus = '恢复失败：${res['error'] ?? '未知错误'}';
        _webdavStatusOk = false;
      }
    });
    _showSnack(_webdavStatus);
    if (res['ok'] == true) {
      await _loadEngine();
    }
  }

  // ------------------------------------------------------------ 本地备份

  Future<void> _createBackup() async {
    if (_backupBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    setState(() => _backupBusy = true);
    final Map<String, dynamic> res =
        await bridge.call('backup.local.create', <String, dynamic>{'manual': true});
    if (!mounted) return;
    setState(() => _backupBusy = false);
    if (res['ok'] == true) {
      final Object? file = res['file'];
      String name = '备份';
      if (file is Map) {
        name = _fileNameOf(Map<String, dynamic>.from(file));
      }
      _showSnack('已创建本地备份：$name');
      await _fetchBackups();
    } else {
      _showSnack('备份失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _restoreLocal(Map<String, dynamic> file) async {
    if (_backupBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final String path = '${file['path'] ?? ''}';
    if (path.isEmpty) {
      _showSnack('备份文件缺少路径，无法恢复');
      return;
    }
    final bool confirmed = await _confirm(
      '恢复本地备份',
      '会用「${_fileNameOf(file)}」导入当前数据，当前数据可能被覆盖。确定恢复吗？',
      '恢复',
    );
    if (!confirmed || !mounted) return;
    setState(() => _backupBusy = true);
    final Map<String, dynamic> res =
        await bridge.call('backup.local.restore', <String, dynamic>{'path': path});
    if (!mounted) return;
    setState(() => _backupBusy = false);
    if (res['ok'] == true) {
      _showSnack('已恢复备份：${_fileNameOf(file)}');
      await _loadEngine();
    } else {
      _showSnack('恢复失败：${res['error'] ?? '未知错误'}');
    }
  }

  Future<void> _pruneBackups() async {
    if (_backupBusy) return;
    final NativeBridge? bridge = _bridge;
    if (bridge == null) return;
    final bool confirmed = await _confirm(
      '清理旧备份',
      '会删除超过保留天数的自动备份（手动备份不受影响）。确定清理吗？',
      '清理',
    );
    if (!confirmed || !mounted) return;
    setState(() => _backupBusy = true);
    final Map<String, dynamic> res = await bridge.call('backup.local.prune');
    if (!mounted) return;
    setState(() => _backupBusy = false);
    if (res['ok'] == true) {
      _showSnack('已清理 ${_countOf(res['removed'])} 份旧备份');
      await _fetchBackups();
    } else {
      _showSnack('清理失败：${res['error'] ?? '未知错误'}');
    }
  }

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

  List<MapEntry<String, double>> _topBias() {
    final Map<String, dynamic> raw = _bias['tag_bias'] is Map ? Map<String, dynamic>.from(_bias['tag_bias'] as Map) : <String, dynamic>{};
    final List<MapEntry<String, double>> list = raw.entries
        .where((MapEntry<String, dynamic> e) => e.value is num)
        .map((MapEntry<String, dynamic> e) => MapEntry<String, double>(e.key, (e.value as num).toDouble()))
        .toList()
      ..sort((MapEntry<String, double> a, MapEntry<String, double> b) => (b.value - 0.5).abs().compareTo((a.value - 0.5).abs()));
    return list.take(10).toList();
  }

  String _fmtBiasKey(String key) {
    final int idx = key.indexOf(':');
    if (idx < 0) return key;
    final String dim = key.substring(0, idx);
    const Map<String, String> labels = <String, String>{
      'genre': '题材', 'tone': '基调', 'pace': '节奏', 'era': '时代', 'audience': '受众', 'theme': '主题',
    };
    return '${labels[dim] ?? dim}·${key.substring(idx + 1)}';
  }

  void _showSnack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  Widget _appearanceCard() {
    final AppPrefs prefs = AppPrefsScope.of(context);
    final Color muted = Theme.of(context).colorScheme.onSurfaceVariant;
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: _card('外观与字体', <Widget>[
        Text('主题', style: TextStyle(fontSize: 12, color: kMuted)),
        const SizedBox(height: 6),
        SegmentedButton<ThemeMode>(
          segments: const <ButtonSegment<ThemeMode>>[
            ButtonSegment<ThemeMode>(
              value: ThemeMode.system,
              label: Text('跟随系统'),
              icon: Icon(Icons.brightness_auto_outlined, size: 18),
            ),
            ButtonSegment<ThemeMode>(
              value: ThemeMode.light,
              label: Text('浅色'),
              icon: Icon(Icons.light_mode_outlined, size: 18),
            ),
            ButtonSegment<ThemeMode>(
              value: ThemeMode.dark,
              label: Text('深色'),
              icon: Icon(Icons.dark_mode_outlined, size: 18),
            ),
          ],
          selected: <ThemeMode>{prefs.themeMode},
          onSelectionChanged: (Set<ThemeMode> value) {
            prefs.setThemeMode(value.first);
          },
        ),
        const SizedBox(height: 14),
        Row(
          children: <Widget>[
            Text('正文字号', style: TextStyle(fontSize: 12, color: kMuted)),
            Expanded(
              child: Slider(
                value: prefs.fontSize,
                min: 14,
                max: 30,
                divisions: 16,
                label: prefs.fontSize.round().toString(),
                onChanged: prefs.setFontSize,
              ),
            ),
            Text('${prefs.fontSize.round()}',
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        Row(
          children: <Widget>[
            Text('行距', style: TextStyle(fontSize: 12, color: kMuted)),
            Expanded(
              child: Slider(
                value: prefs.lineHeight,
                min: 1.4,
                max: 2.2,
                divisions: 8,
                label: prefs.lineHeight.toStringAsFixed(1),
                onChanged: prefs.setLineHeight,
              ),
            ),
            Text(prefs.lineHeight.toStringAsFixed(1),
                style: TextStyle(fontSize: 12, color: kMuted)),
          ],
        ),
        DropdownButtonFormField<String>(
          initialValue: prefs.fontFamily,
          decoration: const InputDecoration(
            labelText: '字体',
            isDense: true,
            border: OutlineInputBorder(),
          ),
          items: const <DropdownMenuItem<String>>[
            DropdownMenuItem<String>(value: '', child: Text('系统默认')),
            DropdownMenuItem<String>(
                value: 'Noto Serif CJK SC', child: Text('宋体（衬线）')),
            DropdownMenuItem<String>(
                value: 'Noto Sans CJK SC', child: Text('黑体（无衬线）')),
          ],
          onChanged: (String? value) {
            if (value != null) prefs.setFontFamily(value);
          },
        ),
        const SizedBox(height: 12),
        Row(
          children: <Widget>[
            Expanded(
              child: SegmentedButton<String>(
                segments: const <ButtonSegment<String>>[
                  ButtonSegment<String>(
                      value: 'ibooks',
                      label: Text('仿真书架'),
                      icon: Icon(Icons.view_module_outlined, size: 18)),
                  ButtonSegment<String>(
                      value: 'list',
                      label: Text('列表'),
                      icon: Icon(Icons.view_list_outlined, size: 18)),
                ],
                selected: <String>{prefs.shelfView},
                onSelectionChanged: (Set<String> value) {
                  prefs.setShelfView(value.first);
                },
              ),
            ),
          ],
        ),
        const SizedBox(height: 8),
        Text(
          '字号、行距与字体同时用于阅读器和书单正文；深色主题跟随系统时会随系统设置切换。',
          style: TextStyle(fontSize: 11, color: muted, height: 1.5),
        ),
      ]),
    );
  }

  Widget _libraryCard() {
    return Padding(
      padding: const EdgeInsets.only(bottom: 12),
      child: _card('书库与书源', <Widget>[
        if (widget.onOpenCatalog != null)
          ListTile(
            contentPadding: EdgeInsets.zero,
            leading: const Icon(Icons.local_library_outlined),
            title: const Text('线上书库 / 目录'),
            subtitle: const Text('按标签、格式筛选，搜索后加入书架'),
            trailing: const Icon(Icons.chevron_right),
            onTap: widget.onOpenCatalog,
          ),
        if (widget.onOpenSources != null)
          ListTile(
            contentPadding: EdgeInsets.zero,
            leading: const Icon(Icons.rss_feed),
            title: const Text('书源管理'),
            subtitle: const Text('导入开源阅读书源，搜索并阅读在线章节'),
            trailing: const Icon(Icons.chevron_right),
            onTap: widget.onOpenSources,
          ),
      ]),
    );
  }

  @override
  Widget build(BuildContext context) {
    final bool dirty = _bookCount != _savedBookCount || (_explore - _savedExplore).abs() > 0.001;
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
            _appearanceCard(),
            if (widget.onOpenCatalog != null || widget.onOpenSources != null)
              _libraryCard(),
            if (_loading)
              const Padding(
                padding: EdgeInsets.symmetric(vertical: 20),
                child: Center(child: CircularProgressIndicator(color: kPrimary)),
              ),
            if (_error.isNotEmpty) ...<Widget>[
              _errorBox(_error),
              const SizedBox(height: 12),
            ],
            _card('本机数据（离线运行，不需要服务器）', <Widget>[
              Text(
                '书库 ${_info['catalog'] ?? 0} 本 · 豆瓣候选 ${_info['douban_pool'] ?? 0} 条 · 口味反馈 ${_info['feedback'] ?? 0} 条 · 历史书单 ${_info['booklists'] ?? 0} 天',
                style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
              ),
              const SizedBox(height: 8),
              Row(
                children: <Widget>[
                  Expanded(
                    child: OutlinedButton.icon(
                      onPressed: _importing || _local == null ? null : _importFromFile,
                      icon: const Icon(Icons.file_open_outlined, size: 18),
                      label: Text(_importing ? '导入中…' : '导入桌面数据'),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 4),
              Row(
                children: <Widget>[
                  Expanded(
                    child: OutlinedButton.icon(
                      onPressed: _importing || _local == null ? null : _importFromClipboard,
                      icon: const Icon(Icons.content_paste_rounded, size: 18),
                      label: const Text('从剪贴板粘贴 JSON'),
                    ),
                  ),
                ],
              ),
              const SizedBox(height: 6),
              Text(
                '在电脑端打开 http://127.0.0.1:8000/api/export/bundle 导出 JSON 文件，传到手机后在上面「导入桌面数据」选择即可（纯本地解析）。',
                style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
              ),
            ]),
            _card('推荐设置', <Widget>[
              Row(
                children: <Widget>[
                  Text('每日推荐本数', style: TextStyle(fontSize: 14, color: kInk)),
                  const Spacer(),
                  Text('$_bookCount 本', style: const TextStyle(fontSize: 14, color: kPrimary, fontWeight: FontWeight.w600)),
                ],
              ),
              Slider(
                value: _bookCount.toDouble(),
                min: 1,
                max: 50,
                divisions: 49,
                label: '$_bookCount',
                activeColor: kPrimary,
                onChanged: _saving ? null : (double v) => setState(() => _bookCount = v.round()),
              ),
              Row(
                children: <Widget>[
                  Text('探索比例', style: TextStyle(fontSize: 14, color: kInk)),
                  const SizedBox(width: 8),
                  Tooltip(
                    message: '留多少坑位给不常看的方向，避免书单总是同一类',
                    child: Icon(Icons.info_outline, size: 16, color: kMuted),
                  ),
                  const Spacer(),
                  Text('${(_explore * 100).round()}%', style: const TextStyle(fontSize: 14, color: kPrimary, fontWeight: FontWeight.w600)),
                ],
              ),
              Slider(
                value: _explore,
                min: 0,
                max: 0.5,
                divisions: 10,
                label: '${(_explore * 100).round()}%',
                activeColor: kPrimary,
                onChanged: _saving ? null : (double v) => setState(() => _explore = (v * 20).round() / 20),
              ),
              Row(
                children: <Widget>[
                  Expanded(
                    child: Text(
                      '保存后重新生成今日书单才会按新设置生效。',
                      style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                    ),
                  ),
                  TextButton(
                    onPressed: (_saving || !dirty) ? null : _save,
                    child: Text(_saving ? '保存中…' : '保存'),
                  ),
                ],
              ),
            ]),
            _card('口味模型', <Widget>[
              if (_topBias().isEmpty)
                Text('还没有口味反馈。在书单里点「喜欢」或「不感兴趣」后会显示在这里。', style: TextStyle(fontSize: 12, color: kMuted, height: 1.5))
              else
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: _topBias().map((MapEntry<String, double> e) {
                    final int pct = (e.value * 100).round();
                    return Container(
                      padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 3),
                      decoration: BoxDecoration(
                        color: kPaper,
                        borderRadius: BorderRadius.circular(999),
                        border: Border.all(color: kLine),
                      ),
                      child: Text('${_fmtBiasKey(e.key)} $pct%', style: TextStyle(fontSize: 11.5, color: kInk)),
                    );
                  }).toList(),
                ),
              const SizedBox(height: 6),
              Row(
                children: <Widget>[
                  Expanded(
                    child: Text(
                      '口味由每个标签的 Beta 分布学习；越用越准，可随时重置。',
                      style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                    ),
                  ),
                  TextButton(onPressed: _local == null ? null : _resetTaste, child: const Text('重置口味')),
                ],
              ),
            ]),
            _card('听书 TTS', <Widget>[
              if (_bridge == null)
                _engineNote()
              else ...<Widget>[
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  title: Text('启用听书', style: TextStyle(fontSize: 14, color: kInk)),
                  subtitle: Text('开启或关闭听书功能', style: TextStyle(fontSize: 11, color: kMuted)),
                  value: _ttsEnabled,
                  activeColor: kPrimary,
                  onChanged: _ttsSaving
                      ? null
                      : (bool value) {
                          setState(() => _ttsEnabled = value);
                          _saveTts();
                        },
                ),
                Row(
                  children: <Widget>[
                    Text('语速', style: TextStyle(fontSize: 14, color: kInk)),
                    const Spacer(),
                    Text('${_ttsRate.round()} 词/分钟', style: const TextStyle(fontSize: 14, color: kPrimary, fontWeight: FontWeight.w600)),
                  ],
                ),
                Slider(
                  value: _ttsRate.clamp(80.0, 400.0).toDouble(),
                  min: 80,
                  max: 400,
                  divisions: 64,
                  label: '${_ttsRate.round()}',
                  activeColor: kPrimary,
                  onChanged: _ttsSaving
                      ? null
                      : (double v) => setState(() => _ttsRate = v.roundToDouble()),
                  onChangeEnd: _ttsSaving ? null : (double v) => _saveTts(),
                ),
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  title: Text('自动下一章', style: TextStyle(fontSize: 14, color: kInk)),
                  subtitle: Text('朗读完当前章节后继续读下一章', style: TextStyle(fontSize: 11, color: kMuted)),
                  value: _ttsAutoNext,
                  activeColor: kPrimary,
                  onChanged: _ttsSaving
                      ? null
                      : (bool value) {
                          setState(() => _ttsAutoNext = value);
                          _saveTts();
                        },
                ),
              ],
            ]),
            _card('WebDAV 备份', <Widget>[
              if (_bridge == null)
                _engineNote()
              else ...<Widget>[
                _inputField(
                  _webdavUrlController,
                  'WebDAV 地址',
                  hint: 'https://dav.example.com/remote.php/dav/files/user/',
                ),
                const SizedBox(height: 8),
                _inputField(_webdavUserController, '用户名'),
                const SizedBox(height: 8),
                _inputField(
                  _webdavPassController,
                  '密码',
                  obscure: true,
                  hint: _webdavHasPassword ? '已保存（留空不修改）' : 'WebDAV 密码',
                ),
                const SizedBox(height: 8),
                _inputField(_webdavDirController, '备份目录', hint: '/daily-books/'),
                SwitchListTile(
                  contentPadding: EdgeInsets.zero,
                  dense: true,
                  title: Text('自动同步', style: TextStyle(fontSize: 14, color: kInk)),
                  subtitle: Text('启动 / 退出时自动检查并同步', style: TextStyle(fontSize: 11, color: kMuted)),
                  value: _webdavAutoSync,
                  activeColor: kPrimary,
                  onChanged: _webdavBusy ? null : (bool value) => setState(() => _webdavAutoSync = value),
                ),
                Wrap(
                  spacing: 8,
                  runSpacing: 8,
                  children: <Widget>[
                    OutlinedButton.icon(
                      onPressed: _webdavBusy ? null : () => _saveWebdav(),
                      icon: const Icon(Icons.save_outlined, size: 17),
                      label: const Text('保存配置'),
                    ),
                    OutlinedButton.icon(
                      onPressed: _webdavBusy ? null : _testWebdav,
                      icon: const Icon(Icons.wifi_tethering, size: 17),
                      label: const Text('测试连接'),
                    ),
                    OutlinedButton.icon(
                      onPressed: _webdavBusy ? null : _uploadWebdav,
                      icon: const Icon(Icons.cloud_upload_outlined, size: 17),
                      label: const Text('立即上传'),
                    ),
                    OutlinedButton.icon(
                      onPressed: _webdavBusy ? null : _restoreWebdav,
                      icon: const Icon(Icons.cloud_download_outlined, size: 17),
                      label: const Text('从云端恢复'),
                    ),
                  ],
                ),
                if (_webdavBusy)
                  const Padding(
                    padding: EdgeInsets.only(top: 8),
                    child: LinearProgressIndicator(color: kPrimary),
                  ),
                if (_webdavStatus.isNotEmpty) ...<Widget>[
                  const SizedBox(height: 8),
                  Text(
                    _webdavStatus,
                    style: TextStyle(
                      fontSize: 12,
                      color: _webdavStatusOk ? kSuccess : kDanger,
                      height: 1.4,
                    ),
                  ),
                ],
                const SizedBox(height: 4),
                Text(
                  '密码保存在本机加密存储里，设置列表与备份中不会出现明文。',
                  style: TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                ),
              ],
            ]),
            _card('本地备份', <Widget>[
              if (_bridge == null)
                _engineNote()
              else ...<Widget>[
                Row(
                  children: <Widget>[
                    Expanded(
                      child: OutlinedButton.icon(
                        onPressed: _backupBusy ? null : _createBackup,
                        icon: const Icon(Icons.backup_outlined, size: 18),
                        label: const Text('立即备份'),
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: OutlinedButton.icon(
                        onPressed: _backupBusy ? null : _pruneBackups,
                        icon: const Icon(Icons.cleaning_services_outlined, size: 18),
                        label: const Text('清理旧备份'),
                      ),
                    ),
                  ],
                ),
                if (_backupBusy)
                  const Padding(
                    padding: EdgeInsets.only(top: 8),
                    child: LinearProgressIndicator(color: kPrimary),
                  ),
                const SizedBox(height: 8),
                if (_backups.isEmpty)
                  Text('还没有本地备份。', style: TextStyle(fontSize: 12, color: kMuted, height: 1.5))
                else
                  ..._backups.map(_backupRow),
              ],
            ]),
            _card('关于', <Widget>[
              Text('每日书单 App 3.0.0', style: TextStyle(fontSize: 14, color: kInk)),
              const SizedBox(height: 6),
              Text(
                '完全本地运行：推荐引擎、多维标签、口味学习、书库检索全部在手机本机计算，不需要电脑或服务器。'
                '推荐书单毫秒级生成。下载会打开系统浏览器访问 Z-Library 页面，由浏览器完成下载。',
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
          Text(title, style: TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
          const SizedBox(height: 6),
          ...children,
        ],
      ),
    );
  }

  Widget _engineNote() {
    return Container(
      width: double.infinity,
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
          SizedBox(width: 8),
          Expanded(
            child: Text(
              '需要 Rust 引擎：当前未加载 libdailybooks.so，该功能暂不可用。旧书单、线上书库、推荐设置不受影响。',
              style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
            ),
          ),
        ],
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
      enabled: !_webdavBusy,
      style: TextStyle(fontSize: 13, color: kInk),
      decoration: InputDecoration(
        labelText: label,
        hintText: hint,
        isDense: true,
        labelStyle: TextStyle(fontSize: 13, color: kMuted),
        hintStyle: TextStyle(fontSize: 12, color: kMuted),
        contentPadding: const EdgeInsets.symmetric(horizontal: 10, vertical: 10),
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

  Widget _backupRow(Map<String, dynamic> file) {
    final String path = '${file['path'] ?? ''}';
    final String name = _fileNameOf(file);
    final String time = _fmtTime(file['created_at']);
    final String size = _fmtSize(file['size']);
    return Container(
      margin: const EdgeInsets.only(bottom: 6),
      padding: const EdgeInsets.fromLTRB(10, 8, 4, 8),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: kLine),
      ),
      child: Row(
        children: <Widget>[
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text(
                  name,
                  style: TextStyle(fontSize: 12.5, color: kInk, fontWeight: FontWeight.w600),
                  maxLines: 1,
                  overflow: TextOverflow.ellipsis,
                ),
                const SizedBox(height: 3),
                Text(
                  '${time.isEmpty ? '时间未知' : time}${size.isEmpty ? '' : ' · $size'}',
                  style: TextStyle(fontSize: 11, color: kMuted),
                ),
              ],
            ),
          ),
          TextButton(
            onPressed: _backupBusy || path.isEmpty ? null : () => _restoreLocal(file),
            child: const Text('恢复'),
          ),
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
            child: Text(message, style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
          ),
        ],
      ),
    );
  }
}

double _numOf(Object? raw) {
  if (raw is num) return raw.toDouble();
  if (raw is String) return double.tryParse(raw) ?? 0;
  return 0;
}

int _countOf(Object? raw) {
  if (raw is num) return raw.toInt();
  if (raw is List) return raw.length;
  return 0;
}

String _fmtTime(Object? raw) {
  if (raw is num) {
    final double value = raw.toDouble();
    if (value <= 0) return '';
    final bool milliseconds = value > 100000000000;
    final DateTime dt = DateTime.fromMillisecondsSinceEpoch(
      milliseconds ? value.round() : (value * 1000).round(),
    );
    String two(int n) => n.toString().padLeft(2, '0');
    return '${dt.year}-${two(dt.month)}-${two(dt.day)} ${two(dt.hour)}:${two(dt.minute)}';
  }
  return '${raw ?? ''}';
}

String _fmtSize(Object? raw) {
  if (raw is! num) return '${raw ?? ''}';
  final double value = raw.toDouble();
  if (value < 1024) return '${value.round()} B';
  if (value < 1024 * 1024) return '${(value / 1024).toStringAsFixed(1)} KB';
  if (value < 1024 * 1024 * 1024) return '${(value / (1024 * 1024)).toStringAsFixed(2)} MB';
  return '${(value / (1024 * 1024 * 1024)).toStringAsFixed(2)} GB';
}

String _fileNameOf(Map<String, dynamic> file) {
  final String name = '${file['name'] ?? ''}';
  if (name.isNotEmpty) return name;
  final String path = '${file['path'] ?? ''}';
  if (path.contains('/')) return path.split('/').last;
  if (path.contains('\\')) return path.split('\\').last;
  return path.isEmpty ? '备份文件' : path;
}
