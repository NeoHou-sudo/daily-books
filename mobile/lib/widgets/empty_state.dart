import 'package:flutter/material.dart';

import '../theme/app_theme.dart';

/// 空状态种类，决定默认图标、标题与提示文案。
enum EmptyStateKind {
  /// 书架还是空的。
  emptyShelf,

  /// 筛选后没有结果。
  filtered,

  /// 网络 / 引擎请求失败（可重试）。
  failed,

  /// Rust 引擎不可用（书架、阅读进度依赖它）。
  engineUnavailable,

  /// 封面取不到（显示设计封面）。
  noCover,
}

/// 空状态 / 失败重试 / 引导三合一。
///
/// 用法：`EmptyState(kind: EmptyStateKind.emptyShelf)`、
/// `EmptyState(kind: EmptyStateKind.failed, message: ..., onRetry: ...)`、
/// `EmptyState(kind: EmptyStateKind.filtered)`。
class EmptyState extends StatelessWidget {
  const EmptyState({
    super.key,
    required this.kind,
    this.title,
    this.message,
    this.onRetry,
    this.actions = const <EmptyStateAction>[],
    this.compact = false,
  });

  final EmptyStateKind kind;

  /// 留空时按 [kind] 取默认文案。
  final String? title;
  final String? message;
  final VoidCallback? onRetry;
  final List<EmptyStateAction> actions;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    final String headline = title ?? _defaultTitle(kind);
    final String body = message ?? _defaultMessage(kind);
    final IconData icon = _defaultIcon(kind);
    final Widget bodyText = Padding(
      padding: const EdgeInsets.symmetric(horizontal: 28),
      child: Text(
        body,
        textAlign: TextAlign.center,
        style: TextStyle(fontSize: 12.5, color: kMuted, height: 1.55),
      ),
    );

    return Center(
      child: Padding(
        padding: EdgeInsets.symmetric(
          horizontal: 24,
          vertical: compact ? 28 : 56,
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          children: <Widget>[
            Icon(icon, size: compact ? 32 : 42, color: kMuted),
            const SizedBox(height: 10),
            Text(
              headline,
              textAlign: TextAlign.center,
              style: TextStyle(
                fontSize: 14.5,
                fontWeight: FontWeight.w600,
                color: kInk,
              ),
            ),
            if (body.isNotEmpty) ...<Widget>[
              const SizedBox(height: 6),
              bodyText,
            ],
            if (onRetry != null) ...<Widget>[
              const SizedBox(height: 14),
              OutlinedButton.icon(
                onPressed: onRetry,
                icon: const Icon(Icons.refresh, size: 17),
                label: const Text('重试'),
              ),
            ],
            if (actions.isNotEmpty) ...<Widget>[
              const SizedBox(height: 16),
              Column(
                children: <Widget>[
                  for (final EmptyStateAction action in actions) ...<Widget>[
                    action.build(context),
                    const SizedBox(height: 8),
                  ],
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }

  static IconData _defaultIcon(EmptyStateKind kind) {
    switch (kind) {
      case EmptyStateKind.emptyShelf:
        return Icons.bookmarks_outlined;
      case EmptyStateKind.filtered:
        return Icons.search_off;
      case EmptyStateKind.failed:
        return Icons.cloud_off_outlined;
      case EmptyStateKind.engineUnavailable:
        return Icons.memory_outlined;
      case EmptyStateKind.noCover:
        return Icons.image_outlined;
    }
  }

  static String _defaultTitle(EmptyStateKind kind) {
    switch (kind) {
      case EmptyStateKind.emptyShelf:
        return '书架还是空的';
      case EmptyStateKind.filtered:
        return '没有符合条件的书';
      case EmptyStateKind.failed:
        return '加载失败';
      case EmptyStateKind.engineUnavailable:
        return '需要 Rust 引擎';
      case EmptyStateKind.noCover:
        return '暂无封面';
    }
  }

  static String _defaultMessage(EmptyStateKind kind) {
    switch (kind) {
      case EmptyStateKind.emptyShelf:
        return '可以从「推荐图书」挑几本加入书架，或导入本地 TXT / EPUB / PDF。';
      case EmptyStateKind.filtered:
        return '换个分组、状态或关键词试试。';
      case EmptyStateKind.failed:
        return '网络或引擎出错了，稍后重试。';
      case EmptyStateKind.engineUnavailable:
        return '未加载 libdailybooks.so，书架与阅读进度暂不可用。';
      case EmptyStateKind.noCover:
        return '封面取不到时会自动生成一张设计封面。';
    }
  }
}

/// 空状态里的引导按钮（书架：导入本地文件 / 去推荐 / 去书源）。
class EmptyStateAction {
  const EmptyStateAction.icon({
    required this.label,
    required this.icon,
    required this.onPressed,
    this.filled = false,
  });

  final String label;
  final IconData icon;
  final VoidCallback onPressed;
  final bool filled;

  Widget build(BuildContext context) {
    final ColorScheme scheme = Theme.of(context).colorScheme;
    if (filled) {
      return FilledButton.icon(
        onPressed: onPressed,
        style: FilledButton.styleFrom(
          backgroundColor: kPrimary,
          foregroundColor: scheme.onPrimary,
          minimumSize: const Size(0, 42),
          shape:
              RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
        ),
        icon: Icon(icon, size: 18),
        label: Text(label),
      );
    }
    return OutlinedButton.icon(
      onPressed: onPressed,
      style: OutlinedButton.styleFrom(
        foregroundColor: kInk,
        side: BorderSide(color: kLine),
        minimumSize: const Size(0, 42),
        shape: RoundedRectangleBorder(borderRadius: BorderRadius.circular(12)),
      ),
      icon: Icon(icon, size: 18),
      label: Text(label),
    );
  }
}
