/// TXT 自绘分页：用 [TextPainter] 按容器宽高 / 字号 / 行高把全文切成页。
///
/// 纯 Dart + Flutter painting，不依赖任何原生插件，桌面 / 安卓共用同一套排版模型：
/// - [pages] 记录每一页的起止字符偏移（`start` 含、`end` 不含），页与页首尾相接；
/// - 翻页 / 恢复进度只需要字符偏移，跨字号、横竖屏重排后仍能定位到同一段文字。
library;

import 'dart:ui' show LineMetrics, Offset, TextDirection, TextPosition, TextRange;

import 'package:flutter/painting.dart' show TextPainter, TextSpan, TextStyle;

/// 一页文字在全文中的字符区间 `[start, end)`。
class TxtPage {
  const TxtPage({required this.start, required this.end});

  final int start;
  final int end;

  int get length => end - start;

  @override
  String toString() => 'TxtPage($start..$end)';
}

int _probeLineStart(TextPainter painter, double x, double y) {
  final TextPosition guess = painter.getPositionForOffset(Offset(x, y));
  int start = guess.offset;
  final TextRange boundary = painter.getLineBoundary(guess);
  if (boundary.isValid) start = boundary.start;
  return start;
}

/// 把一段纯文本切成页的结果。
///
/// 用 [TxtPaginator.paginate] 创建；文本为空时 [pages] 为空列表。
class TxtPaginator {
  TxtPaginator._({
    required this.text,
    required this.pages,
    required this.style,
    required this.width,
    required this.height,
  });

  /// 参与分页的完整原文（与 [pages] 的偏移一一对应）。
  final String text;

  /// 页列表，按阅读顺序排列。
  final List<TxtPage> pages;

  /// 分页时使用的字号 / 行高 / 字体样式。
  final TextStyle style;

  /// 分页时使用的可用宽度（通常是容器宽减去左右内边距）。
  final double width;

  /// 分页时使用的可用高度（通常是容器高减去上下内边距）。
  final double height;

  int get pageCount => pages.length;

  bool get isEmpty => pages.isEmpty;

  /// 按容器尺寸与文字样式把 [text] 切成页。
  ///
  /// - [width] / [height] 非正数或无限大时退回到 320 × 480，避免死循环或除零；
  /// - 单行比整页还高时也会独占一页（保证字符偏移不丢）。
  factory TxtPaginator.paginate({
    required String text,
    required double width,
    required double height,
    required TextStyle style,
  }) {
    final double safeWidth = (width.isFinite && width > 0) ? width : 320.0;
    final double safeHeight = (height.isFinite && height > 0) ? height : 480.0;
    if (text.isEmpty) {
      return TxtPaginator._(
        text: text,
        pages: const <TxtPage>[],
        style: style,
        width: safeWidth,
        height: safeHeight,
      );
    }

    final TextPainter painter = TextPainter(
      text: TextSpan(text: text, style: style),
      textDirection: TextDirection.ltr,
      maxLines: null,
    )..layout(maxWidth: safeWidth);

    final List<LineMetrics> metrics = painter.computeLineMetrics();
    if (metrics.isEmpty) {
      // 极端情况（例如零宽字符）：整段当作一页，至少保证内容不丢。
      painter.dispose();
      return TxtPaginator._(
        text: text,
        pages: <TxtPage>[TxtPage(start: 0, end: text.length)],
        style: style,
        width: safeWidth,
        height: safeHeight,
      );
    }

    // 1) 取每一行在全文里的起始字符偏移（与 metrics 一一对应）。
    //
    // 探测点不要取 x=0：自动换行处「上一行末尾」和「下一行开头」是同一个字符偏移，
    // x=0 容易命中边界导致 getLineBoundary 返回上一行。往行内挪 2px 可稳定命中本行。
    final double probeX = safeWidth > 8 ? 2.0 : safeWidth * 0.25;
    final List<int> lineStarts = <int>[];
    for (int i = 0; i < metrics.length; i++) {
      final LineMetrics line = metrics[i];
      final double top = line.baseline - line.ascent;
      final double y = top + (line.height > 0 ? line.height / 2 : 0.0);
      int start = _probeLineStart(painter, probeX, y);
      if (i > 0 && start <= lineStarts.last) {
        // 少数空行 / 极窄字符可能仍命中上一行，改在行中部再探测一次。
        final int mid = _probeLineStart(painter, safeWidth * 0.5, y);
        if (mid > lineStarts.last) start = mid;
      }
      if (start < 0) start = 0;
      if (start > text.length) start = text.length;
      // 保证单调不减，避免异常字体测量让行序倒退。
      if (lineStarts.isNotEmpty && start < lineStarts.last) {
        start = lineStarts.last;
      }
      lineStarts.add(start);
    }

    // 2) 逐行累加高度，超过页高就在该行行首换页。
    final List<TxtPage> rawPages = <TxtPage>[];
    int pageStartChar = 0;
    double used = 0;
    for (int i = 0; i < metrics.length; i++) {
      final double rawLineHeight = metrics[i].height;
      final double lineHeight = rawLineHeight > 0 ? rawLineHeight : 1.0;
      final int lineStart = lineStarts[i];
      final bool overflows = used + lineHeight > safeHeight + 0.01;
      if (overflows && used > 0 && lineStart > pageStartChar) {
        rawPages.add(TxtPage(start: pageStartChar, end: lineStart));
        pageStartChar = lineStart;
        used = 0;
      }
      used += lineHeight;
    }
    rawPages.add(TxtPage(start: pageStartChar, end: text.length));

    painter.dispose();

    // 3) 去掉因末尾换行产生的空页；若全部为空则至少保留一整页。
    final List<TxtPage> pages =
        rawPages.where((TxtPage page) => page.end > page.start).toList(growable: false);
    if (pages.isEmpty) {
      return TxtPaginator._(
        text: text,
        pages: <TxtPage>[TxtPage(start: 0, end: text.length)],
        style: style,
        width: safeWidth,
        height: safeHeight,
      );
    }
    return TxtPaginator._(
      text: text,
      pages: pages,
      style: style,
      width: safeWidth,
      height: safeHeight,
    );
  }

  /// 找到包含字符 [offset] 的页码（越界自动收敛到第一页 / 最后一页）。
  int getPageForOffset(int offset) {
    if (pages.isEmpty) return 0;
    final int target = offset < 0 ? 0 : (offset > text.length ? text.length : offset);
    int low = 0;
    int high = pages.length - 1;
    while (low < high) {
      final int mid = (low + high + 1) >> 1;
      if (pages[mid].start <= target) {
        low = mid;
      } else {
        high = mid - 1;
      }
    }
    return low;
  }

  /// 第 [pageIndex] 页对应的原文（页码越界自动收敛）。
  String pageText(int pageIndex) {
    if (pages.isEmpty) return '';
    final int index = pageIndex < 0 ? 0 : (pageIndex >= pages.length ? pages.length - 1 : pageIndex);
    final TxtPage page = pages[index];
    return text.substring(page.start, page.end);
  }

  /// 第 [pageIndex] 页的字符区间（页码越界自动收敛）。
  TxtPage pageAt(int pageIndex) {
    if (pages.isEmpty) return const TxtPage(start: 0, end: 0);
    final int index = pageIndex < 0 ? 0 : (pageIndex >= pages.length ? pages.length - 1 : pageIndex);
    return pages[index];
  }
}
