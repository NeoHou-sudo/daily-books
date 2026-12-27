/// 目录底部弹层：章节列表 + 章节搜索 + 当前章高亮 + 点击跳转。
library;

import 'package:flutter/material.dart';

import 'reader_theme.dart';

/// 一条目录项（由调用方从 `sources.toc` 或 TXT 分章结果构造）。
class TocEntry {
  const TocEntry({
    required this.index,
    required this.title,
    this.volume = false,
    this.pageIndex = -1,
    this.locator = '',
  });

  /// 章节序号（TXT 分章 / 在线目录一致，从 0 开始）。
  final int index;

  final String title;

  /// 是否为「卷」级标题（仅作视觉分组）。
  final bool volume;

  /// 跳转所需页码（TXT 分页后传入；-1 表示按章节跳转）。
  final int pageIndex;

  /// EPUB 目录项的跳转地址（epub.js 的 href / CFI）；其它格式为空串。
  final String locator;
}

/// 打开目录弹层。[current] 为当前章节序号，[onSelect] 返回用户选中的章节序号。
Future<int?> showTocSheet(
  BuildContext context, {
  required List<TocEntry> entries,
  required int current,
  required ReaderPalette palette,
  required String title,
  required bool loading,
  required bool canSearch,
}) {
  return showModalBottomSheet<int>(
    context: context,
    isScrollControlled: true,
    backgroundColor: palette.panel,
    shape: const RoundedRectangleBorder(
      borderRadius: BorderRadius.vertical(top: Radius.circular(16)),
    ),
    builder: (BuildContext ctx) => _TocSheet(
      entries: entries,
      current: current,
      palette: palette,
      title: title,
      loading: loading,
      canSearch: canSearch,
    ),
  );
}

class _TocSheet extends StatefulWidget {
  const _TocSheet({
    required this.entries,
    required this.current,
    required this.palette,
    required this.title,
    required this.loading,
    required this.canSearch,
  });

  final List<TocEntry> entries;
  final int current;
  final ReaderPalette palette;
  final String title;
  final bool loading;
  final bool canSearch;

  @override
  State<_TocSheet> createState() => _TocSheetState();
}

class _TocSheetState extends State<_TocSheet> {
  final TextEditingController _searchController = TextEditingController();
  String _query = '';

  ReaderPalette get _palette => widget.palette;
  Color get _ink => _palette.foreground;
  Color get _muted => _palette.muted;
  Color get _line => _palette.border;
  Color get _surface => _palette.background;

  @override
  void dispose() {
    _searchController.dispose();
    super.dispose();
  }

  List<TocEntry> get _visible {
    final String query = _query.trim().toLowerCase();
    if (query.isEmpty) return widget.entries;
    return widget.entries
        .where((TocEntry entry) => entry.title.toLowerCase().contains(query))
        .toList(growable: false);
  }

  void _scrollToCurrent() {
    final List<TocEntry> visible = _visible;
    final int target = visible.indexWhere((TocEntry e) => e.index == widget.current);
    if (target < 0) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted) return;
      final ScrollController controller = _listController;
      if (!controller.hasClients) return;
      controller.animateTo((target * 52.0).clamp(0.0, controller.position.maxScrollExtent),
          duration: const Duration(milliseconds: 260), curve: Curves.easeOut);
    });
  }

  final ScrollController _listController = ScrollController();

  @override
  Widget build(BuildContext context) {
    final double bottom = MediaQuery.of(context).padding.bottom;
    final List<TocEntry> visible = _visible;
    return DraggableScrollableSheet(
      initialChildSize: 0.72,
      minChildSize: 0.4,
      maxChildSize: 0.94,
      expand: false,
      builder: (BuildContext ctx, ScrollController scrollController) {
        return Column(
          children: <Widget>[
            _handle(),
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 2, 16, 8),
              child: Row(
                children: <Widget>[
                  Expanded(
                    child: Text(
                      widget.title,
                      maxLines: 1,
                      overflow: TextOverflow.ellipsis,
                      style: TextStyle(fontSize: 16, fontWeight: FontWeight.w700, color: _ink),
                    ),
                  ),
                  TextButton(
                    onPressed: () => Navigator.of(context).pop(),
                    child: Text('关闭', style: TextStyle(color: _muted, fontSize: 13)),
                  ),
                ],
              ),
            ),
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 16),
              child: _searchField(),
            ),
            const SizedBox(height: 6),
            Expanded(
              child: widget.loading && widget.entries.isEmpty
                  ? const Center(child: CircularProgressIndicator())
                  : visible.isEmpty
                      ? Padding(
                          padding: const EdgeInsets.all(24),
                          child: Center(
                            child: Text(
                              _query.trim().isEmpty ? '目录为空' : '没有匹配的章节',
                              style: TextStyle(fontSize: 13, color: _muted),
                            ),
                          ),
                        )
                      : ListView.builder(
                          controller: _listController,
                          itemCount: visible.length,
                          itemBuilder: (BuildContext ctx, int i) => _row(visible[i]),
                        ),
            ),
            SizedBox(height: bottom),
          ],
        );
      },
    );
  }

  Widget _handle() {
    return Center(
      child: Container(
        width: 38,
        height: 4,
        margin: const EdgeInsets.only(top: 8, bottom: 4),
        decoration: BoxDecoration(
          color: _line,
          borderRadius: BorderRadius.circular(2),
        ),
      ),
    );
  }

  Widget _searchField() {
    return Container(
      height: 38,
      padding: const EdgeInsets.symmetric(horizontal: 12),
      decoration: BoxDecoration(
        color: _surface,
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: _line),
      ),
      child: Row(
        children: <Widget>[
          Icon(Icons.search, size: 17, color: _muted),
          const SizedBox(width: 8),
          Expanded(
            child: TextField(
              controller: _searchController,
              autofocus: widget.canSearch,
              onChanged: (String value) {
                setState(() => _query = value);
                _scrollToCurrent();
              },
              style: TextStyle(fontSize: 13, color: _ink),
              cursorColor: _ink,
              decoration: const InputDecoration(
                isCollapsed: true,
                border: InputBorder.none,
                hintText: '搜索章节',
                hintStyle: TextStyle(fontSize: 13),
              ),
            ),
          ),
          if (_query.isNotEmpty)
            IconButton(
              onPressed: () {
                _searchController.clear();
                setState(() => _query = '');
              },
              icon: Icon(Icons.close, size: 15, color: _muted),
              padding: EdgeInsets.zero,
              constraints: const BoxConstraints.tightFor(width: 28, height: 28),
            ),
        ],
      ),
    );
  }

  Widget _row(TocEntry entry) {
    final bool selected = entry.index == widget.current;
    return InkWell(
      onTap: () => Navigator.of(context).pop(entry.index),
      child: Container(
        padding: const EdgeInsets.symmetric(horizontal: 16, vertical: 11),
        // 选中底色写进 decoration（不能同时给 `color`，会断言失败）。
        decoration: BoxDecoration(
          color: selected ? _palette.foreground.withOpacity(0.09) : null,
          border: Border(bottom: BorderSide(color: _line)),
        ),
        child: Row(
          children: <Widget>[
            if (selected) ...<Widget>[
              Icon(Icons.check_circle, size: 15, color: _ink),
              const SizedBox(width: 6),
            ],
            Expanded(
              child: Text(
                entry.title,
                maxLines: 2,
                overflow: TextOverflow.ellipsis,
                style: TextStyle(
                  fontSize: entry.volume ? 13.5 : 14,
                  color: entry.volume ? _muted : _ink,
                  fontWeight: selected ? FontWeight.w700 : FontWeight.w400,
                  height: 1.4,
                ),
              ),
            ),
          ],
        ),
      ),
    );
  }
}