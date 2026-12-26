import 'package:daily_books/reader/epub_pdf_view.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('EPUB / PDF 搜索结果解析', () {
    test('解析正常结果', () {
      const String raw =
          '[{"index":12,"snippet":"…前文 关键词 后文…"},{"index":40,"snippet":"句首 关键词 句尾"}]';
      final List<ReaderSearchHit> hits = parseSearchHits(raw);
      expect(hits.length, 2);
      expect(hits.first.index, 12);
      expect(hits.first.snippet, '…前文 关键词 后文…');
      expect(hits.last.index, 40);
      expect(hits.last.snippet, '句首 关键词 句尾');
    });

    test('空数组与坏输入都返回空列表，不抛异常', () {
      expect(parseSearchHits('[]'), isEmpty);
      expect(parseSearchHits(''), isEmpty);
      expect(parseSearchHits('   '), isEmpty);
      expect(parseSearchHits('not json'), isEmpty);
      expect(parseSearchHits('{"index":1,"snippet":"x"}'), isEmpty);
      expect(parseSearchHits('[1,2,3]'), isEmpty);
    });

    test('缺失字段的项用空串 / -1 兜底', () {
      final List<ReaderSearchHit> hits = parseSearchHits('[{"snippet":"只有片段"}]');
      expect(hits.length, 1);
      expect(hits.single.snippet, '只有片段');
      expect(hits.single.index, -1);
    });

    test('片段与偏移都缺的项被丢弃', () {
      expect(parseSearchHits('[{"index":0,"snippet":""}]'), isEmpty);
      expect(parseSearchHits('["garbage"]'), isEmpty);
    });

    test('index 是字符串数字时也能解析', () {
      final List<ReaderSearchHit> hits =
          parseSearchHits('[{"index":"77","snippet":"片段"}]');
      expect(hits.single.index, 77);
    });

    test('ReaderSearchHit 是纯数据类', () {
      const ReaderSearchHit hit = ReaderSearchHit(index: 5, snippet: 's');
      expect(hit.index, 5);
      expect(hit.snippet, 's');
    });
  });
}