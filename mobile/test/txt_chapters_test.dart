import 'package:daily_books/reader/txt_chapters.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('切不出标题时整本一章', () {
    final String text = '这是一段没有任何章节标题的正文。\n第二行继续写下去，也没有标题。';
    final List<TxtChapter> chapters = splitTxtChapters(text, bookTitle: '无名之书');
    expect(chapters.length, 1);
    expect(chapters.single.index, 0);
    expect(chapters.single.title, '无名之书');
    expect(chapters.single.start, 0);
    expect(chapters.single.volume, isFalse);
  });

  test('空文本不产生章节', () {
    expect(splitTxtChapters(''), isEmpty);
  });

  test('中文数字与阿拉伯数字标题都能识别', () {
    final StringBuffer buffer = StringBuffer();
    for (int i = 0; i < 5; i++) {
      buffer.writeln('第${i + 1}章 测试标题 $i');
      buffer.writeln('这是正文，长度足够让下一段成为独立段落，'
          '再写一点，保证与下一个标题之间有超过两百个字的间隔，避免被当成伪标题过滤掉。'
          '继续填充文字继续填充文字继续填充文字继续填充文字继续填充文字。');
    }
    final List<TxtChapter> chapters = splitTxtChapters(buffer.toString(), bookTitle: 'B');
    expect(chapters.length, 5);
    expect(chapters.first.index, 0);
    expect(chapters.last.index, 4);
    expect(chapters.first.title, '第1章 测试标题 0');
    expect(chapters.last.title, '第5章 测试标题 4');
  });

  test('章节偏移覆盖全文且不重叠', () {
    final StringBuffer buffer = StringBuffer();
    buffer.writeln('第一章 开篇');
    buffer.writeln('正文一，' * 40);
    buffer.writeln('第二章 中段');
    buffer.writeln('正文二，' * 40);
    buffer.writeln('第三章 结尾');
    buffer.writeln('正文三，' * 40);
    final String text = buffer.toString();

    final List<TxtChapter> chapters = splitTxtChapters(text, bookTitle: 'C');
    expect(chapters.length, 3);
    expect(chapters.first.start, 0);
    for (int i = 0; i < chapters.length; i++) {
      final TxtChapter chapter = chapters[i];
      expect(chapter.end, greaterThan(chapter.start), reason: '章节不能为空');
      if (i + 1 < chapters.length) {
        expect(chapters[i + 1].start, greaterThanOrEqualTo(chapter.end),
            reason: '章节不能重叠');
      }
    }
    // 每一章的正文起点都落在原文内。
    for (final TxtChapter chapter in chapters) {
      expect(chapter.end, lessThanOrEqualTo(text.length));
      expect(text.substring(chapter.start, chapter.end), contains(chapter.title.trim()));
    }
  });

  test('卷级标题被标记为 volume', () {
    final String text = '第一卷 江湖\n' +
        ('卷内正文，' * 60) +
        '\n第一卷之外的第二卷 沙场\n' +
        ('再一段正文，' * 60);
    final List<TxtChapter> chapters = splitTxtChapters(text, bookTitle: 'V');
    expect(chapters.length, 2);
    expect(chapters.first.volume, isTrue);
    expect(chapters.last.volume, isTrue);
  });

  test('chapterIndexOf 定位正确且越界收敛', () {
    final String text = '第一章 甲\n' +
        ('正文一，' * 60) +
        '\n第二章 乙\n' +
        ('正文二，' * 60);
    final List<TxtChapter> chapters = splitTxtChapters(text, bookTitle: 'I');
    expect(chapters.length, 2);

    expect(chapterIndexOf(chapters, 0), 0);
    expect(chapterIndexOf(chapters, chapters.first.end), 0);
    expect(chapterIndexOf(chapters, chapters.last.start), 1);
    expect(chapterIndexOf(chapters, chapters.last.end), 1);
    expect(chapterIndexOf(chapters, -5), 0);
    expect(chapterIndexOf(chapters, 1000000), 1);
    expect(chapterIndexOf(const <TxtChapter>[], 10), 0);
  });
}