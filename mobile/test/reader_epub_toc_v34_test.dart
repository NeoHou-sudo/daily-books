import 'package:daily_books/reader/epub_pdf_view.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/reader/toc_sheet.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('EPUB/PDF 排版透传', () {
    test('EpubTypography 把全部排版项转成 JS 参数', () {
      final EpubTypography typography = EpubTypography(
        fontSize: 20,
        lineHeight: 1.9,
        paragraphSpacing: 14,
        fontWeight: ReaderFontWeight.bold,
        alignment: ReaderAlign.justify,
        firstLineIndent: 2,
        fontFamily: 'Noto Serif CJK SC',
        paddingLeft: 22,
        paddingRight: 18,
        paddingTop: 10,
        paddingBottom: 12,
      );
      final Map<String, Object?> json = typography.toJson();
      expect(json['fontSize'], 20);
      expect(json['lineHeight'], 1.9);
      expect(json['paragraphSpacing'], 14);
      expect(json['fontWeight'], ReaderFontWeight.bold.id);
      expect(json['alignment'], ReaderAlign.justify.id);
      expect(json['firstLineIndent'], 2);
      expect(json['fontFamily'], 'Noto Serif CJK SC');
      expect(json['paddingLeft'], 22);
      expect(json['paddingRight'], 18);
      expect(json['paddingTop'], 10);
      expect(json['paddingBottom'], 12);
    });

    test('默认排版项：正常字重、左对齐、无缩进', () {
      const EpubTypography typography = EpubTypography(
        fontSize: 18,
        lineHeight: 1.8,
      );
      final Map<String, Object?> json = typography.toJson();
      expect(json['fontWeight'], ReaderFontWeight.normal.id);
      expect(json['alignment'], ReaderAlign.left.id);
      expect(json['firstLineIndent'], 0);
      expect(json['fontFamily'], '');
    });

    test('EpubTypography 是 JSON 可编码的（能直接喂给 JS）', () {
      final EpubTypography typography = EpubTypography(
        fontSize: 18,
        lineHeight: 1.8,
        fontWeight: ReaderFontWeight.light,
      );
      // toJson 里的值全部是基本类型，直接能被 jsonEncode。
      expect(typography.toJson().values.every((Object? v) =>
          v is num || v is String || v is bool || v == null), isTrue);
    });
  });

  group('EPUB 目录解析', () {
    test('parseTocEntries 解析 spine / locations 生成的目录', () {
      final List<TocEntry> entries = parseTocEntries(
        '[{"index":0,"title":"第一章 起点"},{"index":1,"title":"第二章 转折"}]',
      );
      expect(entries.length, 2);
      expect(entries.first.title, '第一章 起点');
      expect(entries.first.index, 0);
      expect(entries.last.title, '第二章 转折');
    });

    test('带子项的目录项标成卷级（子项由 JS 侧展平，这里不递归）', () {
      final List<TocEntry> entries = parseTocEntries(
        '[{"index":0,"title":"第一卷","subitems":[{"index":1,"title":"序章"}]}]',
      );
      // 展平是 JS 侧 getToc 的职责；Dart 侧只按顶层条目建目录。
      expect(entries.length, 1);
      expect(entries.single.title, '第一卷');
      expect(entries.single.volume, isTrue);
    });

    test('坏输入一律返回空列表，不抛异常', () {
      expect(parseTocEntries(''), isEmpty);
      expect(parseTocEntries('不是数组'), isEmpty);
      expect(parseTocEntries('['), isEmpty);
      expect(parseTocEntries('[]'), isEmpty);
      // 标题为空的项被丢掉。
      expect(parseTocEntries('[{"index":0,"title":""}]'), isEmpty);
    });
  });
}