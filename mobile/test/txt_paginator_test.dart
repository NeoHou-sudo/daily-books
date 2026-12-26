import 'package:daily_books/reader/txt_paginator.dart';
import 'package:flutter/painting.dart';
import 'package:flutter_test/flutter_test.dart';

const TextStyle _style = TextStyle(fontSize: 16, height: 1.6, color: Color(0xFF000000));

String _longText() {
  final StringBuffer buffer = StringBuffer();
  for (int i = 0; i < 40; i++) {
    buffer.writeln('第${i + 1}段：夜色像一层薄薄的墨，慢慢洇开在书页上。'
        '他把台灯拧亮了一点，继续读下去——故事还很长，路也很长。');
    if (i % 7 == 6) {
      buffer.writeln('');
    }
  }
  return buffer.toString();
}

void main() {
  testWidgets('空文本没有页，访问不越界', (WidgetTester tester) async {
    final TxtPaginator paginator = TxtPaginator.paginate(
      text: '',
      width: 300,
      height: 400,
      style: _style,
    );
    expect(paginator.pageCount, 0);
    expect(paginator.isEmpty, isTrue);
    expect(paginator.pageText(0), '');
    expect(paginator.pageText(-3), '');
    expect(paginator.getPageForOffset(0), 0);
    expect(paginator.getPageForOffset(9999), 0);
  });

  testWidgets('短文本排在一页内', (WidgetTester tester) async {
    const String text = '春眠不觉晓，处处闻啼鸟。';
    final TxtPaginator paginator = TxtPaginator.paginate(
      text: text,
      width: 300,
      height: 400,
      style: _style,
    );
    expect(paginator.pageCount, 1);
    expect(paginator.pageText(0), text);
    expect(paginator.pages.single.start, 0);
    expect(paginator.pages.single.end, text.length);
    expect(paginator.getPageForOffset(0), 0);
    expect(paginator.getPageForOffset(text.length), 0);
  });

  testWidgets('长文本按页切分且偏移连续覆盖全文', (WidgetTester tester) async {
    final String text = _longText();
    final TxtPaginator paginator = TxtPaginator.paginate(
      text: text,
      width: 220,
      height: 180,
      style: _style,
    );

    expect(paginator.pageCount, greaterThan(1));
    expect(paginator.pages.first.start, 0);
    expect(paginator.pages.last.end, text.length);

    final StringBuffer rebuilt = StringBuffer();
    for (int i = 0; i < paginator.pages.length; i++) {
      final TxtPage page = paginator.pages[i];
      expect(page.end, greaterThan(page.start), reason: '不应有空页');
      expect(paginator.pageText(i), text.substring(page.start, page.end));
      rebuilt.write(paginator.pageText(i));
      if (i + 1 < paginator.pages.length) {
        // 页首尾相接，不丢字也不重字。
        expect(page.end, paginator.pages[i + 1].start);
      }
      // 页内任意偏移都落回本页。
      expect(paginator.getPageForOffset(page.start), i);
      expect(paginator.getPageForOffset(page.end - 1), i);
    }
    expect(rebuilt.toString(), text);
    // 最后一页末尾偏移仍映射到最后一页。
    expect(paginator.getPageForOffset(text.length), paginator.pageCount - 1);
    // 页码越界自动收敛。
    expect(paginator.pageText(-1), paginator.pageText(0));
    expect(paginator.pageText(9999), paginator.pageText(paginator.pageCount - 1));
    expect(paginator.pageAt(9999).start, paginator.pages.last.start);
  });

  testWidgets('页高越大页数不增；字号越大页数不减', (WidgetTester tester) async {
    final String text = _longText();
    final TxtPaginator small = TxtPaginator.paginate(
      text: text,
      width: 220,
      height: 160,
      style: _style,
    );
    final TxtPaginator tall = TxtPaginator.paginate(
      text: text,
      width: 220,
      height: 320,
      style: _style,
    );
    expect(tall.pageCount, lessThanOrEqualTo(small.pageCount));

    final TxtPaginator big = TxtPaginator.paginate(
      text: text,
      width: 220,
      height: 180,
      style: const TextStyle(fontSize: 24, height: 1.8, color: Color(0xFF000000)),
    );
    final TxtPaginator normal = TxtPaginator.paginate(
      text: text,
      width: 220,
      height: 180,
      style: _style,
    );
    expect(big.pageCount, greaterThanOrEqualTo(normal.pageCount));
  });

  testWidgets('没有换行的超长单行不会丢字或死循环', (WidgetTester tester) async {
    final String text = 'a' * 600;
    final TxtPaginator paginator = TxtPaginator.paginate(
      text: text,
      width: 200,
      height: 120,
      style: _style,
    );
    expect(paginator.pageCount, greaterThan(1));
    final StringBuffer rebuilt = StringBuffer();
    for (int i = 0; i < paginator.pageCount; i++) {
      rebuilt.write(paginator.pageText(i));
    }
    expect(rebuilt.toString(), text);
    expect(paginator.pages.first.start, 0);
    expect(paginator.pages.last.end, text.length);
  });

  testWidgets('非法尺寸回退到安全值仍可正常分页', (WidgetTester tester) async {
    const String text = '尺寸为 0 或无限大时不应抛异常。';
    final TxtPaginator zero = TxtPaginator.paginate(
      text: text,
      width: 0,
      height: double.infinity,
      style: _style,
    );
    expect(zero.pageCount, 1);
    expect(zero.pageText(0), text);
    expect(zero.width, 320.0);
    expect(zero.height, 480.0);
  });
}
