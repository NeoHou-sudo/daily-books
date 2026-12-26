import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';

/// 重复某个字符 [count] 次（`'a' * n` 不是常量表达式，只能运行时算）。
String _repeat(String char, int count) => char * count;

void main() {
  group('书内全文搜索', () {
    test('中文关键词命中并带前后 20 字片段', () {
      const String text = '前文一段话。他在书页间找到了那把钥匙。'
          '后文又写了很多别的事情，一直写到结尾处。';
      final List<BookSearchHit> hits = searchTextInBook(text, '钥匙');
      expect(hits.length, 1);
      // 偏移是字符位置：正文长度 39，「钥匙」在第 16 个字符起。
      expect(hits.single.offset, 16);
      expect(hits.single.offset, text.indexOf('钥匙'));
      expect(hits.single.snippet, contains('钥匙'));
      // 片段前后应有内容，不是空串。
      expect(hits.single.snippet.length, greaterThan('钥匙'.length));
    });

    test('英文大小写不敏感', () {
      final List<BookSearchHit> hits = searchTextInBook(
        'The FLUTTER framework loads fast. Flutter is fast.',
        'flutter',
      );
      expect(hits.length, 2);
      expect(hits[0].offset, 4);
      expect(hits[1].offset, 34);
    });

    test('关键词前后各 20 字，片段空白被压缩', () {
      final String text = _repeat('a', 40) + '\n\n换行关键词' + _repeat('b', 40);
      final List<BookSearchHit> hits = searchTextInBook(text, '换行');
      expect(hits.length, 1);
      expect(hits.single.snippet, contains('换行关键词'));
      // 压缩后的片段里不该再有换行。
      expect(hits.single.snippet.contains('\n'), isFalse);
    });

    test('搜不到关键词返回空列表', () {
      expect(searchTextInBook('随便一段正文', '不存在'), isEmpty);
    });

    test('空关键词 / 空正文 / 空白关键词都返回空', () {
      expect(searchTextInBook('正文内容', ''), isEmpty);
      expect(searchTextInBook('', '关键词'), isEmpty);
      expect(searchTextInBook('   ', '   '), isEmpty);
      expect(searchTextInBook('', ''), isEmpty);
    });

    test('结果数量有 200 条上限', () {
      final StringBuffer buffer = StringBuffer();
      for (int i = 0; i < 500; i++) {
        buffer.write('目标词 出现第 ${i + 1} 次。');
      }
      final List<BookSearchHit> hits = searchTextInBook(buffer.toString(), '目标词');
      expect(hits.length, maxSearchResults);
      expect(hits.length, 200);
    });

    test('自定义上限生效', () {
      final StringBuffer buffer = StringBuffer();
      for (int i = 0; i < 50; i++) {
        buffer.write('甲乙 第 ${i + 1} 处。');
      }
      final List<BookSearchHit> hits =
          searchTextInBook(buffer.toString(), '甲乙', limit: 5);
      expect(hits.length, 5);
    });

    test('同一处相邻命中不会死循环（连续推进）', () {
      // 相邻重复的关键词：每次从上一命中末尾往后找，保证循环能结束。
      const String text = '词词词词词';
      final List<BookSearchHit> hits = searchTextInBook(text, '词词');
      expect(hits.length, greaterThan(0));
      expect(hits.length, lessThan(text.length));
    });

    test('首尾命中处的片段带省略号提示', () {
      final String text = '开头关键词在句首' + _repeat('x', 40) + '结尾';
      final List<BookSearchHit> hits = searchTextInBook(text, '开头');
      expect(hits.single.snippet.startsWith('…'), isFalse);
      final String text2 = _repeat('y', 40) + '结尾关键词';
      final List<BookSearchHit> hits2 = searchTextInBook(text2, '结尾');
      expect(hits2.single.snippet, startsWith('…'));
      expect(hits2.single.snippet.endsWith('…'), isFalse);
    });

    test('片段整理只压缩空白', () {
      expect(formatSearchSnippet('  甲   乙\n丙 '), '甲 乙 丙');
    });
  });
}