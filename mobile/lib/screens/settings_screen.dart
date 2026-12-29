import 'package:flutter/material.dart';
import 'package:url_launcher/url_launcher.dart';

import '../api/gateway.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'achievements_screen.dart';
import 'about_screen.dart';
import 'data_screen.dart';
import 'llm_screen.dart';
import 'reader_prefs_screen.dart';
import 'replace_rules_screen.dart';
import 'zlib_screen.dart';

/// 设置首页：一级目录（我的阅读 / 阅读体验 / 内容与账号 / 数据 / 关于 / 更新与支持）。
///
/// 安卓端完全离线运行，数据保存在 App 私有目录，不需要后端服务。
/// 需要引擎的具体设置下沉到二级页面，本页只负责跳转与入口说明。
class SettingsScreen extends StatefulWidget {
  const SettingsScreen({
    super.key,
    required this.client,
    this.bridge,
    this.onLoggedOut = _noop,
    this.onLoggedIn,
    this.onOpenCatalog,
    this.onOpenSources,
  });

  final BooksGateway client;
  final NativeBridge? bridge;
  final VoidCallback onLoggedOut;

  /// Z-Library 登录成功后回调（用于让推荐页自动重拉）。
  final VoidCallback? onLoggedIn;

  /// 二级入口：线上书库 / 书源管理（由主壳 push 现有页面）。
  final VoidCallback? onOpenCatalog;
  final VoidCallback? onOpenSources;

  static void _noop() {}

  @override
  State<SettingsScreen> createState() => _SettingsScreenState();
}

class _SettingsScreenState extends State<SettingsScreen> {
  bool get _engineReady => widget.bridge?.available ?? false;
  bool _checkingUpdate = false;

  /// 项目主页（点 Star 用）。
  static const String _repoUrl = 'https://github.com/NeoHou-sudo/daily-books';

  String get _currentVersion {
    final String v = '${widget.bridge?.info['version'] ?? ''}'.trim();
    return v;
  }

  void _snack(String message) {
    if (!mounted) return;
    ScaffoldMessenger.of(context).showSnackBar(SnackBar(content: Text(message)));
  }

  Future<void> _openUrl(String url) async {
    final Uri? uri = Uri.tryParse(url.trim());
    if (uri == null || url.trim().isEmpty) {
      _snack('链接无效');
      return;
    }
    final bool ok = await launchUrl(uri, mode: LaunchMode.externalApplication);
    if (!ok) _snack('打不开链接，请检查是否安装了浏览器');
  }

  /// 检测更新：问 Rust（GitHub 最新 Release），有新版就弹窗，点「去下载」打开浏览器。
  Future<void> _checkUpdate() async {
    final NativeBridge? bridge = widget.bridge;
    if (bridge == null || !bridge.available || _checkingUpdate) return;
    setState(() => _checkingUpdate = true);
    final Map<String, dynamic> res = await bridge.call('app.check_update');
    if (!mounted) return;
    setState(() => _checkingUpdate = false);
    if (res['ok'] != true) {
      _snack('${res['error'] ?? '检测更新失败'}');
      return;
    }
    final String current = '${res['current'] ?? ''}';
    final String latest = '${res['latest'] ?? ''}';
    if (res['has_update'] != true) {
      _snack('已经是最新版本 v$current');
      return;
    }
    final String notes = '${res['notes'] ?? ''}';
    final String url = '${res['url'] ?? ''}';
    final String apkUrl = '${res['apk_url'] ?? ''}';
    final bool? go = await showDialog<bool>(
      context: context,
      builder: (BuildContext dialogContext) {
        final List<String> lines = notes
            .split('\n')
            .where((String line) => line.trim().isNotEmpty)
            .take(12)
            .toList();
        return AlertDialog(
          title: Text('发现新版本 v$latest'),
          content: SizedBox(
            width: double.maxFinite,
            child: SingleChildScrollView(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: <Widget>[
                  Text('当前版本 v$current',
                      style: TextStyle(fontSize: 13, color: kMuted)),
                  if (lines.isNotEmpty) ...<Widget>[
                    const SizedBox(height: 10),
                    for (final String line in lines)
                      Padding(
                        padding: const EdgeInsets.only(bottom: 4),
                        child: Text(line,
                            style: TextStyle(fontSize: 13, color: kInk, height: 1.5)),
                      ),
                  ],
                  const SizedBox(height: 10),
                  Text(
                    '点「去下载」会在浏览器里打开 GitHub 发布页，下载安装包覆盖安装即可，书架和设置不会丢。',
                    style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
                  ),
                ],
              ),
            ),
          ),
          actions: <Widget>[
            TextButton(
              onPressed: () => Navigator.of(dialogContext).pop(false),
              child: const Text('以后再说'),
            ),
            FilledButton(
              style: FilledButton.styleFrom(backgroundColor: kPrimary),
              onPressed: () => Navigator.of(dialogContext).pop(true),
              child: const Text('去下载'),
            ),
          ],
        );
      },
    );
    if (go == true) {
      await _openUrl(apkUrl.isNotEmpty ? apkUrl : url);
    }
  }

  void _push(Widget page) {
    Navigator.of(context).push(MaterialPageRoute<void>(builder: (BuildContext context) => page));
  }

  void _openReaderPrefs() => _push(const ReaderPrefsPage());

  void _openReplaceRules() => _push(const ReplaceRulesScreen());

  void _openZlib() =>
      _push(ZlibraryScreen(bridge: widget.bridge, onLoggedIn: widget.onLoggedIn));

  void _openLlm() => _push(LlmScreen(bridge: widget.bridge));

  void _openData() => _push(DataPage(client: widget.client, bridge: widget.bridge));
  void _openAchievements() => _push(AchievementsScreen(bridge: widget.bridge));

  void _openAbout() => _push(const AboutPage());

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('设置')),
      body: ListView(
        // 底部留白避开悬浮胶囊栏，否则最后一个分组（关于 / 更新）会被挡住。
        padding: EdgeInsets.fromLTRB(
            12, 8, 12, 96 + MediaQuery.viewPaddingOf(context).bottom),
        children: <Widget>[
          if (!_engineReady) _engineNote(),
          _group('我的阅读', <Widget>[_achievementsEntry()]),
          _group('阅读体验', <Widget>[_readerEntry(), _replaceRulesEntry()]),
          _group('内容与账号', <Widget>[
            _catalogEntry(),
            _zlibEntry(),
            _llmEntry(),
            _sourcesEntry(),
          ]),
          _group('数据', <Widget>[_dataEntry()]),
          _group('关于', <Widget>[_aboutEntry()]),
          _group('更新与支持', <Widget>[_updateEntry(), _starEntry()]),
        ],
      ),
    );
  }

  Widget _engineNote() {
    return Container(
      margin: const EdgeInsets.only(bottom: 12),
      padding: const EdgeInsets.all(12),
      decoration: BoxDecoration(
        color: kPaper,
        borderRadius: BorderRadius.circular(12),
        border: Border.all(color: kLine),
      ),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Icon(Icons.memory, size: 18, color: kMuted),
          const SizedBox(width: 8),
          Expanded(
            child: Text(
              '本机引擎未加载（libdailybooks.so）：Z-Library、大模型、听书与备份功能暂不可用，其余设置不受影响。',
              style: TextStyle(fontSize: 12, color: kMuted, height: 1.5),
            ),
          ),
        ],
      ),
    );
  }

  Widget _group(String title, List<Widget> entries) {
    if (entries.isEmpty) return const SizedBox.shrink();
    return Container(
      margin: const EdgeInsets.only(bottom: 14),
      padding: const EdgeInsets.only(top: 8, bottom: 4),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(16),
        border: Border.all(color: kLine),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: <Widget>[
          Padding(
            padding: const EdgeInsets.fromLTRB(14, 4, 14, 2),
            child: Text(title,
                style:
                    TextStyle(fontSize: 12, color: kMuted, letterSpacing: 1)),
          ),
          ...entries,
        ],
      ),
    );
  }

  Widget _entry({
    required IconData icon,
    required String title,
    String? subtitle,
    required VoidCallback? onTap,
  }) {
    final bool enabled = onTap != null;
    return Material(
      color: Colors.transparent,
      child: ListTile(
        contentPadding: const EdgeInsets.symmetric(horizontal: 14),
        leading: Icon(icon, color: enabled ? kPrimary : kMuted),
        title: Text(
          title,
          style: TextStyle(fontSize: 14, color: enabled ? kInk : kMuted),
        ),
        subtitle: subtitle == null
            ? null
            : Text(subtitle, style: TextStyle(fontSize: 12, color: kMuted)),
        trailing: Icon(Icons.chevron_right, color: kMuted),
        enabled: enabled,
        onTap: onTap,
      ),
    );
  }

  Widget _achievementsEntry() => _entry(
        icon: Icons.emoji_events_outlined,
        title: '阅读生涯',
        subtitle: '累计时长、字数、读完本数与节约金额',
        onTap: _openAchievements,
      );

  Widget _readerEntry() => _entry(
        icon: Icons.palette_outlined,
        title: '阅读体验',
        subtitle: '主题、字号、行距、字体与书架样式',
        onTap: _openReaderPrefs,
      );

  Widget _replaceRulesEntry() => _entry(
        icon: Icons.text_fields,
        title: '文字替换',
        subtitle: '把书里的广告行、乱码符号替换掉（本地书、在线书都生效）',
        onTap: _openReplaceRules,
      );

  Widget _catalogEntry() => _entry(
        icon: Icons.local_library_outlined,
        title: '线上书库 / 目录',
        subtitle: '按标签、格式筛选，搜索后加入书架',
        onTap: widget.onOpenCatalog,
      );

  Widget _zlibEntry() => _entry(
        icon: Icons.cloud_download_outlined,
        title: 'Z-Library 与隐私',
        subtitle:
            _engineReady ? '登录、授权范围、内容过滤与历史清除' : '需要本机引擎',
        onTap: _engineReady ? _openZlib : null,
      );

  Widget _llmEntry() => _entry(
        icon: Icons.auto_awesome_outlined,
        title: '大模型',
        subtitle: _engineReady ? '服务商与推荐理由生成' : '需要本机引擎',
        onTap: _engineReady ? _openLlm : null,
      );

  Widget _sourcesEntry() => _entry(
        icon: Icons.rss_feed,
        title: '书源管理',
        subtitle: '导入开源阅读书源，搜索并阅读在线章节',
        onTap: widget.onOpenSources,
      );

  Widget _dataEntry() => _entry(
        icon: Icons.folder_outlined,
        title: '数据',
        subtitle: '本机数据与导入、推荐设置、口味反馈、听书、备份',
        onTap: _openData,
      );

  Widget _aboutEntry() => _entry(
        icon: Icons.info_outline,
        title: '关于',
        subtitle: '版本与开源许可',
        onTap: _openAbout,
      );

  Widget _updateEntry() => _entry(
        icon: Icons.system_update_alt,
        title: _checkingUpdate ? '正在检查更新…' : '检测更新',
        subtitle: _currentVersion.isEmpty
            ? '从 GitHub 检查是否有新版本'
            : '从 GitHub 检查是否有新版本（当前 v$_currentVersion）',
        onTap: (_engineReady && !_checkingUpdate) ? _checkUpdate : null,
      );

  Widget _starEntry() => _entry(
        icon: Icons.star_border_rounded,
        title: '给作者点个 Star',
        subtitle: '在 GitHub 上打开项目主页，点右上角 Star 支持一下',
        onTap: () => _openUrl(_repoUrl),
      );
}