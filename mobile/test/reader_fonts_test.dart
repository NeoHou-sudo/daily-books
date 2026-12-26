import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  setUp(clearCustomFonts);

  group('字体列表合并', () {
    test('默认只有两个预置字体', () {
      expect(readerFontList(), hasLength(2));
      expect(readerFontList().map((ReaderFont f) => f.id).toList(),
          <String>['serif', 'sans']);
    });

    test('导入字体后合并到列表末尾', () {
      registerCustomFont('思源宋体');
      registerCustomFont('方正硬笔');
      final List<ReaderFont> fonts = readerFontList();
      expect(fonts.length, 4);
      expect(fonts.last.id, 'custom:方正硬笔');
      expect(fonts.last.label, '（已导入）方正硬笔');
      expect(fonts.last.family, '方正硬笔');
      // 预置项顺序不变。
      expect(fonts[0].id, 'serif');
      expect(fonts[1].id, 'sans');
    });

    test('同名导入只注册一次（去重）', () {
      registerCustomFont('思源宋体', path: '/tmp/a.ttf');
      registerCustomFont('思源宋体', path: '/tmp/b.ttf');
      expect(customFonts.length, 1);
      expect(readerFontList(), hasLength(3));
    });

    test('没有自定义字体时 readerFontList 返回原常量列表', () {
      expect(identical(readerFontList(), readerFonts), isTrue);
    });
  });

  group('按 id 查字体', () {
    test('能查到预置字体', () {
      expect(readerFontById('serif').family, 'Noto Serif CJK SC');
      expect(readerFontById('sans').family, 'Noto Sans CJK SC');
    });

    test('能查到导入的自定义字体', () {
      registerCustomFont('霞鹜文楷');
      final ReaderFont font = readerFontById('custom:霞鹜文楷');
      expect(font.family, '霞鹜文楷');
      expect(font.label, '（已导入）霞鹜文楷');
    });

    test('未知 id 回退到第一个预置字体', () {
      registerCustomFont('临时字体');
      expect(readerFontById('nope').id, readerFonts.first.id);
      expect(readerFontById(null).id, readerFonts.first.id);
    });
  });

  group('导入字体的路径记录', () {
    test('注册时记下路径，供持久化使用', () {
      registerCustomFont('测试字体', path: '/data/fonts/测试字体.ttf');
      expect(customFontPath('custom:测试字体'), '/data/fonts/测试字体.ttf');
    });

    test('没有路径记录时返回空串', () {
      registerCustomFont('无名路径字体');
      expect(customFontPath('custom:无名路径字体'), isEmpty);
      expect(customFontPath('serif'), isEmpty);
    });

    test('清空后列表与路径都清空', () {
      registerCustomFont('甲', path: '/a.ttf');
      registerCustomFont('乙', path: '/b.ttf');
      clearCustomFonts();
      expect(customFonts, isEmpty);
      expect(customFontPath('custom:甲'), isEmpty);
      expect(readerFontById('custom:甲').id, readerFonts.first.id);
    });
  });
}