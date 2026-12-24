import 'package:flutter/material.dart';

import '../api/models.dart';
import '../theme/app_theme.dart';
import 'info_pill.dart';

/// 单本书的下载状态（用于卡片右上角徽标）。
enum BookDownloadState { idle, selected, queued, done, failed }

/// 状态徽标。
class StatusBadge extends StatelessWidget {
  const StatusBadge({super.key, required this.state, this.detail = ''});

  final BookDownloadState state;
  final String detail;

  @override
  Widget build(BuildContext context) {
    Color color;
    String label;
    IconData icon;
    if (state == BookDownloadState.done) {
      color = kSuccess;
      label = '已下载';
      icon = Icons.check_circle_outline;
    } else if (state == BookDownloadState.failed) {
      color = kDanger;
      label = '失败';
      icon = Icons.error_outline;
    } else if (state == BookDownloadState.queued) {
      color = kPrimary;
      label = '下载中';
      icon = Icons.downloading;
    } else if (state == BookDownloadState.selected) {
      color = kPrimary;
      label = '待下载';
      icon = Icons.download_outlined;
    } else {
      color = kMuted;
      label = '未下载';
      icon = Icons.remove_circle_outline;
    }

    final Widget badge = Row(
      mainAxisSize: MainAxisSize.min,
      children: <Widget>[
        Icon(icon, size: 14, color: color),
        const SizedBox(width: 3),
        Text(
          label,
          style: TextStyle(
            fontSize: 11,
            color: color,
            fontWeight: FontWeight.w600,
          ),
        ),
      ],
    );

    if (detail.isEmpty) return badge;
    return Tooltip(message: detail, child: badge);
  }
}

/// 今日书单里的书籍卡片：点击卡片或复选框切换选中。
class BookCard extends StatelessWidget {
  const BookCard({
    super.key,
    required this.book,
    required this.index,
    required this.selected,
    required this.state,
    required this.onToggle,
    this.detail = '',
  });

  final Book book;
  final int index;
  final bool selected;
  final BookDownloadState state;
  final VoidCallback onToggle;
  final String detail;

  @override
  Widget build(BuildContext context) {
    return Container(
      margin: const EdgeInsets.only(bottom: 10),
      decoration: BoxDecoration(
        color: selected ? const Color(0xFFFBF1E5) : kCard,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: selected ? kPrimary : kLine),
      ),
      child: InkWell(
        onTap: onToggle,
        borderRadius: BorderRadius.circular(14),
        child: Padding(
          padding: const EdgeInsets.fromLTRB(12, 12, 6, 12),
          child: Row(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Container(
                width: 30,
                height: 30,
                alignment: Alignment.center,
                decoration: BoxDecoration(
                  color: kPaper,
                  borderRadius: BorderRadius.circular(8),
                  border: Border.all(color: kLine),
                ),
                child: Text(
                  '${index + 1}',
                  style: const TextStyle(
                    fontSize: 13,
                    color: kMuted,
                    fontWeight: FontWeight.w600,
                  ),
                ),
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Column(
                  crossAxisAlignment: CrossAxisAlignment.start,
                  children: <Widget>[
                    Text(
                      book.title.isEmpty ? '未命名' : book.title,
                      style: const TextStyle(
                        fontSize: 16,
                        fontWeight: FontWeight.w600,
                        color: kInk,
                        height: 1.3,
                      ),
                    ),
                    if (book.authorLine.isNotEmpty) ...<Widget>[
                      const SizedBox(height: 4),
                      Text(
                        book.authorLine,
                        style: const TextStyle(fontSize: 12, color: kMuted),
                      ),
                    ],
                    if (book.why.isNotEmpty) ...<Widget>[
                      const SizedBox(height: 6),
                      Text(
                        book.why,
                        style: const TextStyle(
                          fontSize: 13,
                          color: kInk,
                          height: 1.4,
                        ),
                      ),
                    ],
                    if (book.note.isNotEmpty) ...<Widget>[
                      const SizedBox(height: 4),
                      Text(
                        book.note,
                        style: const TextStyle(
                          fontSize: 11,
                          color: kMuted,
                          height: 1.4,
                        ),
                      ),
                    ],
                    const SizedBox(height: 8),
                    Wrap(
                      spacing: 6,
                      runSpacing: 6,
                      crossAxisAlignment: WrapCrossAlignment.center,
                      children: <Widget>[
                        if (book.category.isNotEmpty)
                          InfoPill(text: book.category),
                        if (book.ratingText.isNotEmpty)
                          InfoPill(text: '★ ${book.ratingText}'),
                        if (book.votes > 0)
                          InfoPill(text: '${book.votes} 人评价'),
                        StatusBadge(state: state, detail: detail),
                      ],
                    ),
                  ],
                ),
              ),
              Checkbox(
                value: selected,
                activeColor: kPrimary,
                onChanged: (_) => onToggle(),
              ),
            ],
          ),
        ),
      ),
    );
  }
}

/// 线上书库目录卡片。
class CatalogCard extends StatelessWidget {
  const CatalogCard({super.key, required this.book, this.onTap});

  final CatalogBook book;
  final VoidCallback? onTap;

  @override
  Widget build(BuildContext context) {
    return Container(
      margin: const EdgeInsets.only(bottom: 10),
      decoration: BoxDecoration(
        color: kCard,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: kLine),
      ),
      child: InkWell(
        onTap: onTap,
        borderRadius: BorderRadius.circular(14),
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: <Widget>[
                  Expanded(
                    child: Text(
                      book.title.isEmpty ? '未命名' : book.title,
                      style: const TextStyle(
                        fontSize: 15,
                        fontWeight: FontWeight.w600,
                        color: kInk,
                        height: 1.3,
                      ),
                    ),
                  ),
                  if (book.fileExt.isNotEmpty) ...<Widget>[
                    const SizedBox(width: 8),
                    InfoPill(text: book.fileExt.toUpperCase()),
                  ],
                  if (book.rating != null) ...<Widget>[
                    const SizedBox(width: 6),
                    InfoPill(text: '★ ${book.rating!.toStringAsFixed(1)}'),
                  ],
                ],
              ),
              const SizedBox(height: 4),
              Text(
                book.metaLine,
                style: const TextStyle(fontSize: 12, color: kMuted),
              ),
              if (book.category.isNotEmpty || book.filesize.isNotEmpty) ...<Widget>[
                const SizedBox(height: 8),
                Wrap(
                  spacing: 6,
                  runSpacing: 6,
                  children: <Widget>[
                    if (book.category.isNotEmpty)
                      InfoPill(text: book.category),
                    if (book.filesize.isNotEmpty)
                      InfoPill(text: book.filesize),
                  ],
                ),
              ],
            ],
          ),
        ),
      ),
    );
  }
}
