import 'package:flutter/material.dart';

import '../api/gateway.dart';
import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'about_screen.dart';
import 'data_screen.dart';
import 'llm_screen.dart';
import 'reader_prefs_screen.dart';
import 'zlib_screen.dart';

/// 设置首页：一级目录，四个分组（阅读体验 / 内容与账号 / 数据 / 关于）。
///
/// 安卓端完全离线运行，数据保存在 App 私有目录，不需要后端服务。
/// 需要引擎的具体设置下沉到二级页面，本页只负责跳转与入口说明。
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
  bool get _engineReady => widget.bridge?.available ?? false;

  void _push(Widget page) {
    Navigator.of(context).push(MaterialPageRoute<void>(builder: (BuildContext context) => page));
  }

  void _openReaderPrefs() => _push(const ReaderPrefsPage());

  void _openZlib() => _push(ZlibraryScreen(bridge: widget.bridge));

  void _openLlm() => _push(LlmScreen(bridge: widget.bridge));

  void _openData() => _push(DataPage(client: widget.client, bridge: widget.bridge));

  void _openAbout() => _push(const AboutPage());

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('设置')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          if (!_engineReady) _engineNote(),
          _group('阅读体验', <Widget>[_readerEntry()]),
          _group('内容与账号', <Widget>[
            _catalogEntry(),
            _zlibEntry(),
            _llmEntry(),
            _sourcesEntry(),
          ]),
          _group('数据', <Widget>[_dataEntry()]),
          _group('关于', <Widget>[_aboutEntry()]),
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

  Widget _readerEntry() => _entry(
        icon: Icons.palette_outlined,
        title: '阅读体验',
        subtitle: '主题、字号、行距、字体与书架样式',
        onTap: _openReaderPrefs,
      );

  Widget _catalogEntry() => _entry(
        icon: Icons.local_library_outlined,
        title: '线上书库 / 目录',
        subtitle: '按标签、格式筛选，搜索后加入书架',
        onTap: widget.onOpenCatalog,
      );

  Widget _zlibEntry() => _entry(
        icon: Icons.cloud_download_outlined,
        title: 'Z-Library',
        subtitle: _engineReady ? '登录、获取网址、搜索与下载' : '需要本机引擎',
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
}