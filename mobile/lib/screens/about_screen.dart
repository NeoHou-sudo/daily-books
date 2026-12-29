import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';

/// 关于：版本号与开源许可入口。
class AboutPage extends StatelessWidget {
  const AboutPage({super.key});

  /// 版本号：读引擎给的（`app.info` 的 `version`，与设置页同源）；
  /// 引擎不可用时显示兜底版本号。
  static const String _fallbackVersion = '3.13.0';

  String get _version {
    final String v = '${NativeBridge.instance?.info['version'] ?? ''}'.trim();
    return v.isEmpty ? _fallbackVersion : v;
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('关于')),
      body: ListView(
        padding: const EdgeInsets.fromLTRB(12, 8, 12, 28),
        children: <Widget>[
          Container(
            padding: const EdgeInsets.all(14),
            decoration: BoxDecoration(
              color: kCard,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(color: kLine),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: <Widget>[
                Text('每日书单 App $_version',
                    style: TextStyle(fontSize: 16, color: kInk, fontWeight: FontWeight.w600)),
                const SizedBox(height: 6),
                Text(
                  '完全本地运行：推荐引擎、多维标签、口味学习、书库检索全部在手机本机计算，不需要电脑或服务器。'
                  '推荐书单毫秒级生成。Z-Library 的搜索与下载在本机 Rust 引擎里完成。',
                  style: TextStyle(fontSize: 12, color: kMuted, height: 1.6),
                ),
              ],
            ),
          ),
          const SizedBox(height: 12),
          Container(
            decoration: BoxDecoration(
              color: kCard,
              borderRadius: BorderRadius.circular(16),
              border: Border.all(color: kLine),
            ),
            child: Material(
              color: Colors.transparent,
              child: ListTile(
                leading: Icon(Icons.gavel_outlined),
                title: Text('开源许可'),
                subtitle: Text('查看本 App 使用的开源组件与许可说明'),
                trailing: Icon(Icons.chevron_right),
                onTap: () => _openLicense(context),
              ),
            ),
          ),
        ],
      ),
    );
  }

  static void _openLicense(BuildContext context) {
    showDialog<void>(
      context: context,
      builder: (BuildContext dialogContext) => AlertDialog(
        title: const Text('开源许可'),
        content: const SingleChildScrollView(
          child: Text(
            // v3.11 AC6：许可证改 GPL-3.0，并注明内嵌的开源阅读（Legado）来源。
            '本 App 采用 GPL-3.0 许可；本地书阅读器内嵌开源阅读（LegadoTeam/legado，GPL-3.0，详见 NOTICE）。'
            '第三方组件：Flutter（BSD-3）、Dart SDK、Rust crates（MIT / Apache-2.0 双许可）、'
            'Z-Library 与书源社区共享数据。',
            style: TextStyle(fontSize: 12, height: 1.6),
          ),
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(),
            child: const Text('知道了'),
          ),
        ],
      ),
    );
  }
}