import 'package:flutter/material.dart';

import '../theme/app_theme.dart';

/// 关于：版本号与开源许可入口。
class AboutPage extends StatelessWidget {
  const AboutPage({super.key});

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
                Text('每日书单 App 3.0.0',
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
            '本 App 采用 MIT 许可。'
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