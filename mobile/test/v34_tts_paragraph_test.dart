import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/tts/tts_service.dart';
import 'package:flutter/painting.dart' show TextRange;
import 'package:flutter_test/flutter_test.dart';

/// v3.4 听书：段落切分 / 偏移 / 高亮区间（纯函数）的验收测试。
///
/// 覆盖：按换行切段、段带章节内偏移、跨行段的高亮区间、空行不占段序。
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('splitTtsParagraphs 段落切分与偏移', () {
    test('空文本不切段', () {
      expect(splitTtsParagraphs(''), isEmpty);
      expect(splitTtsParagraphs('   \n  \n '), isEmpty);
    });

    test('按换行切成段落，段序连续', () {
      final List<TtsParagraph> paragraphs =
          splitTtsParagraphs('第一段文字。\n第二段文字。\n第三段文字。');
      expect(paragraphs.length, 3);
      expect(paragraphs.map((TtsParagraph p) => p.index).toList(), <int>[0, 1, 2]);
      expect(paragraphs[0].text, '第一段文字。');
      expect(paragraphs[1].text, '第二段文字。');
      expect(paragraphs[2].text, '第三段文字。');
    });

    test('空行被跳过且不留空洞序号', () {
      final List<TtsParagraph> paragraphs =
          splitTtsParagraphs('一。\n\n二。\n\n\n三。');
      expect(paragraphs.map((TtsParagraph p) => p.text).toList(),
          <String>['一。', '二。', '三。']);
    });

    test('段落偏移落在原文区间内且首尾相接', () {
      const String text = '甲段内容。\n乙段内容较长一些。\n丙段。';
      final List<TtsParagraph> paragraphs = splitTtsParagraphs(text);
      // 每段偏移都不越界，且指向的就是原文对应的那一行。
      for (final TtsParagraph p in paragraphs) {
        expect(p.startOffset, greaterThanOrEqualTo(0));
        expect(p.endOffset, lessThanOrEqualTo(text.length));
        expect(text.substring(p.startOffset, p.endOffset), p.text,
            reason: '段 ${p.index} 的偏移应精确指向它的文字');
      }
      // 第一段从 0 开始，末段结束于原文末尾。
      expect(paragraphs.first.startOffset, 0);
      expect(paragraphs.last.endOffset, text.length);
    });

    test('CRLF 行尾不残留回车', () {
      final List<TtsParagraph> paragraphs = splitTtsParagraphs('一。\r\n二。\r\n');
      expect(paragraphs.map((TtsParagraph p) => p.text).toList(), <String>['一。', '二。']);
    });

    test('行首尾空白只影响朗读文本，不影响偏移', () {
      const String text = '  缩进的段落。  \n普通段落。';
      final List<TtsParagraph> paragraphs = splitTtsParagraphs(text);
      expect(paragraphs[0].text, '缩进的段落。');
      expect(text.substring(paragraphs[0].startOffset, paragraphs[0].endOffset),
          '缩进的段落。');
    });
  });

  group('highlightedLines 高亮区间计算', () {
    test('单行段落只命中自己那一行', () {
      const String text = '第一行。\n第二行。\n第三行。';
      // 「第二行。」在原文里的偏移是 5..9。
      final List<TextRange> ranges = highlightedLines(text, 5, 9);
      expect(ranges.length, 1);
      expect(ranges.single, const TextRange(start: 5, end: 9));
    });

    test('跨行段落命中多行', () {
      const String text = '一行。\n长段落第一句，\n长段落第二句。\n结束行。';
      // 段落从第 2 行开头到第 3 行结尾：应命中两行。
      final int start = text.indexOf('长段落第一句，');
      final int end = start + '长段落第一句，\n长段落第二句。'.length;
      final List<TextRange> ranges = highlightedLines(text, start, end);
      expect(ranges.length, 2);
      expect(ranges.first.start, 4);
      expect(ranges.last.end, end);
    });

    test('区间越界会被夹紧而不是报错', () {
      const String text = '甲。\n乙。';
      expect(highlightedLines(text, -5, 999), isNotEmpty);
      // 夹紧后仍是合法的行区间。
      for (final TextRange r in highlightedLines(text, -5, 999)) {
        expect(r.start, greaterThanOrEqualTo(0));
        expect(r.end, lessThanOrEqualTo(text.length));
      }
    });

    test('空文本或非法区间返回空', () {
      expect(highlightedLines('', 0, 3), isEmpty);
      expect(highlightedLines('有文字', 3, 1), isEmpty);
      expect(highlightedLines('有文字', 2, 2), isEmpty);
    });
  });

  group('TtsHighlight 与 TtsItem 通知标题', () {
    test('高亮区间为空时 isNotEmpty 为假', () {
      expect(const TtsHighlight(start: 0, end: 0).isNotEmpty, isFalse);
      expect(const TtsHighlight(start: 2, end: 5).isNotEmpty, isTrue);
    });

    test('通知标题拼成「书名 · 章节名」', () {
      const TtsItem item = TtsItem(
        chapterIndex: 0,
        title: '第三章',
        text: '正文',
        bookTitle: '斗破苍穹',
      );
      expect(item.notificationTitle, '斗破苍穹 · 第三章');
      // 书名缺失或重复时只显示一项。
      expect(
          const TtsItem(
                  chapterIndex: 0, title: '第三章', text: '正文')
              .notificationTitle,
          '第三章');
      expect(
          const TtsItem(
                  chapterIndex: 0,
                  title: '斗破苍穹',
                  text: '正文',
                  bookTitle: '斗破苍穹')
              .notificationTitle,
          '斗破苍穹');
    });
  });

  group('倍速持久化口径', () {
    test('倍速直接存 0.5–2.0 浮点，读取不再乘除 180', () async {
      // 新口径：写入的就是 1.25 这种浮点，读回来仍是 1.25。
      final double persisted = 1.25;
      expect(persisted, greaterThanOrEqualTo(TtsService.minRate));
      expect(persisted, lessThanOrEqualTo(TtsService.maxRate));
      await TtsService.instance.setRate(persisted);
      expect(TtsService.instance.rate, moreOrLessEquals(persisted, epsilon: 0.01));
    });

    test('倍速会被夹紧到 0.5–2.0', () async {
      await TtsService.instance.setRate(9.0);
      expect(TtsService.instance.rate, TtsService.maxRate);
      await TtsService.instance.setRate(0.01);
      expect(TtsService.instance.rate, TtsService.minRate);
    });
  });
}