import 'package:flutter/material.dart';

import '../rust/native_bridge.dart';
import '../theme/app_theme.dart';
import 'cover_image.dart';
import 'feed_card.dart' show feedTextOf;

/// 书架一行（开源阅读 / Legado 原版样式）。
///
/// 每格 = 封面（3:4）+ 书名（最多两行）+ 阅读进度，没有木质隔板与 3D 倾斜；
/// 长按由调用方弹出「置顶 / 详情 / 更新目录 / 删除」菜单。
class ShelfBoard extends StatelessWidget {
  const ShelfBoard({
    super.key,
    required this.items,
    required this.onTapBook,
    this.progressOf,
    this.onLongPressBook,
    this.overlayOf,
    this.bridge,
  });

  /// 这一排的书（调用方按 3 本切好）。
  final List<Map<String, dynamic>> items;

  final ValueChanged<Map<String, dynamic>> onTapBook;
  final void Function(Map<String, dynamic>)? onLongPressBook;

  /// 返回 0~100 的阅读进度。
  final double Function(Map<String, dynamic>)? progressOf;

  /// 每本书封面上要叠加的内容（选择框等）。
  final Widget? Function(Map<String, dynamic>)? overlayOf;

  final NativeBridge? bridge;

  static const int _perRow = 3;
  static const double _coverAspect = 3 / 4;

  @override
  Widget build(BuildContext context) {
    final List<Widget> row = <Widget>[];
    for (int i = 0; i < _perRow; i++) {
      if (i < items.length) {
        row.add(_cell(items[i]));
      } else {
        row.add(const Expanded(child: SizedBox.shrink()));
      }
    }
    return Padding(
      padding: const EdgeInsets.only(bottom: 14),
      child: Row(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: row,
      ),
    );
  }

  Widget _cell(Map<String, dynamic> entry) {
    final String title = feedTextOf(entry['title'], fallback: '未命名');
    final String author = feedTextOf(entry['author']);
    final String cover = feedTextOf(entry['cover']);
    final double progress = (progressOf ?? _zeroProgress)(entry);
    final Widget? overlay = overlayOf?.call(entry);
    return Expanded(
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 6),
        child: GestureDetector(
          behavior: HitTestBehavior.opaque,
          onTap: () => onTapBook(entry),
          onLongPress:
              onLongPressBook == null ? null : () => onLongPressBook!(entry),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              Hero(
                tag: _heroTag(entry, title),
                child: AspectRatio(
                  aspectRatio: _coverAspect,
                  child: CoverImage(
                    src: cover,
                    title: title,
                    author: author,
                    category: feedTextOf(entry['category']),
                    radius: 6,
                    shadows: true,
                    bridge: bridge,
                    overlay: overlay,
                  ),
                ),
              ),
              const SizedBox(height: 6),
              Text(
                title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: 12.5,
                  height: 1.25,
                  color: kInk,
                  fontWeight: FontWeight.w500,
                ),
              ),
              const SizedBox(height: 2),
              Text(
                _subtitle(entry, author, progress),
                maxLines: 1,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(fontSize: 10.5, color: kMuted),
              ),
            ],
          ),
        ),
      ),
    );
  }

  String _subtitle(Map<String, dynamic> entry, String author, double progress) {
    if (progress > 0) {
      return '已读 ${progress.toStringAsFixed(0)}%';
    }
    if (author.isNotEmpty) return author;
    final String chapter = feedTextOf(entry['chapter_title']);
    return chapter.isNotEmpty ? chapter : '未开始';
  }

  static String _heroTag(Map<String, dynamic> entry, String title) {
    final Object? id = entry['id'];
    if (id != null && '$id'.isNotEmpty && '$id' != '0') return 'shelf-book-$id';
    return 'shelf-book-$title';
  }

  static double _zeroProgress(Map<String, dynamic> _) => 0;
}
