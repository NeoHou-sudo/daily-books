import 'package:file_selector/file_selector.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../api/gateway.dart';
import '../local/local_client.dart';
import '../theme/app_theme.dart';

/// 设置：本机数据导入、每日推荐本数 / 探索比例、口味模型管理。
///
/// 安卓端完全离线运行，数据保存在 App 私有目录，不需要后端服务。
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.client,
    this.onLoggedOut = _noop,
  });

  final BooksGateway client;
  final VoidCallback onLoggedOut;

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

  LocalClient? get _local => widget.client is LocalClient ? widget.client as LocalClient : null;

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
          _explore = explore.toDouble().clamp(0.0, 0.5);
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
                style: const TextStyle(fontSize: 12, color: kMuted, height: 1.5),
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
              const Text(
                '在电脑端打开 http://127.0.0.1:8000/api/export/bundle 导出 JSON 文件，传到手机后在上面「导入桌面数据」选择即可（纯本地解析）。',
                style: TextStyle(fontSize: 11, color: kMuted, height: 1.5),
              ),
            ]),
            _card('推荐设置', <Widget>[
              Row(
                children: <Widget>[
                  const Text('每日推荐本数', style: TextStyle(fontSize: 14, color: kInk)),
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
                  const Text('探索比例', style: TextStyle(fontSize: 14, color: kInk)),
                  const SizedBox(width: 8),
                  const Tooltip(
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
                  const Expanded(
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
                const Text('还没有口味反馈。在书单里点「喜欢」或「不感兴趣」后会显示在这里。', style: TextStyle(fontSize: 12, color: kMuted, height: 1.5))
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
                      child: Text('${_fmtBiasKey(e.key)} $pct%', style: const TextStyle(fontSize: 11.5, color: kInk)),
                    );
                  }).toList(),
                ),
              const SizedBox(height: 6),
              Row(
                children: <Widget>[
                  Expanded(
                    child: Text(
                      '口味由每个标签的 Beta 分布学习；越用越准，可随时重置。',
                      style: const TextStyle(fontSize: 11, color: kMuted, height: 1.4),
                    ),
                  ),
                  TextButton(onPressed: _local == null ? null : _resetTaste, child: const Text('重置口味')),
                ],
              ),
            ]),
            _card('关于', <Widget>[
              const Text('每日书单 App 2.1.0', style: TextStyle(fontSize: 14, color: kInk)),
              const SizedBox(height: 6),
              const Text(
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
          Text(title, style: const TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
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
            child: Text(message, style: const TextStyle(fontSize: 12, color: kDanger, height: 1.5)),
          ),
        ],
      ),
    );
  }
}
