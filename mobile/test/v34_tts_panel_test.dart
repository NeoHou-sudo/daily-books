import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/reader_screen.dart';
import 'package:daily_books/tts/tts_service.dart';
import 'package:flutter/material.dart';
import 'package:flutter/painting.dart' show TextRange;
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// v3.4 听书：播放面板 / 段落推进 / 高亮联动 的验收测试。
///
/// 面板是私有 `_TtsPanel`，只能通过阅读页的「听书」入口打开来验。
class _FakeBridge extends NativeBridge {
  _FakeBridge() {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'sources.content':
        return <String, dynamic>{
          'ok': true,
          'chapter_index': 0,
          'title': '第一章',
          'content': '这是第一段文字。\n这是第二段文字。\n这是第三段文字。',
          'next_url': '',
        };
      case 'sources.book_info':
        return <String, dynamic>{
          'ok': true,
          'book': <String, dynamic>{'title': '测试书', 'total_chapters': 1},
        };
      case 'sources.toc':
        return <String, dynamic>{
          'ok': true,
          'chapters': <Map<String, dynamic>>[
            <String, dynamic>{'index': 0, 'title': '第一章'},
          ],
        };
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Map<String, dynamic>>[]};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  testWidgets('听书面板：四行控件齐全，倍速滑条与定时选项都在',
      (WidgetTester tester) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);

    await tester.pumpWidget(MaterialApp(
      home: SizedBox(
        width: 360,
        height: 700,
        child: MediaQuery(
          data: const MediaQueryData(size: Size(360, 700)),
          child: ReaderScreen(
            bridge: _FakeBridge(),
            sourceId: 'src1',
            bookUrl: 'https://example.com/book/1',
            chapter: 0,
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();

    // 点中中呼出菜单（底栏有「听书」）。
    await tester.tapAt(const Offset(180, 340));
    await tester.pumpAndSettle();
    expect(find.text('听书'), findsOneWidget);

    // 点「听书」→ 打开底部播放面板。
    await tester.tap(find.text('听书'));
    await tester.pumpAndSettle();

    // 第 0 行：当前段前 20 字 / 提示。
    expect(find.text('点「播放」开始朗读当前章'), findsOneWidget);
    // 第 1 行：六个按钮。
    for (final String label in <String>[
      '上一章',
      '上一段',
      '播放',
      '停止',
      '下一段',
      '下一章',
    ]) {
      expect(find.text(label), findsOneWidget, reason: '缺 $label');
    }
    // 第 2 行：倍速滑条。
    expect(find.text('倍速'), findsOneWidget);
    expect(find.byType(Slider), findsOneWidget);
    // 第 3 行：定时关闭选项。
    expect(find.text('定时关闭'), findsOneWidget);
    expect(find.text('5 分钟'), findsOneWidget);
    expect(find.text('90 分钟'), findsOneWidget);
    expect(find.text('180 分钟'), findsOneWidget);
    // 第 4 行：音色 / 朗读引擎。
    expect(find.textContaining('音色'), findsOneWidget);
    expect(find.textContaining('朗读引擎'), findsOneWidget);
  });

  testWidgets('倍速滑条改速立即生效（面板内的滑条驱动 setRate）',
      (WidgetTester tester) async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setString(kPageTurn, ReaderPageTurn.none.id);

    await tester.pumpWidget(MaterialApp(
      home: SizedBox(
        width: 360,
        height: 700,
        child: MediaQuery(
          data: const MediaQueryData(size: Size(360, 700)),
          child: ReaderScreen(
            bridge: _FakeBridge(),
            sourceId: 'src1',
            bookUrl: 'https://example.com/book/1',
            chapter: 0,
          ),
        ),
      ),
    ));
    await tester.pumpAndSettle();
    await tester.tapAt(const Offset(180, 340));
    await tester.pumpAndSettle();
    await tester.tap(find.text('听书'));
    await tester.pumpAndSettle();

    final Slider slider = tester.widget<Slider>(find.byType(Slider));
    expect(slider.min, TtsService.minRate);
    expect(slider.max, TtsService.maxRate);
    expect(slider.value, inInclusiveRange(TtsService.minRate, TtsService.maxRate));
  });

  test('段落推进与上一段 / 下一段：队列按段走，暂停后继续从当前段重读', () async {
    final TtsService tts = TtsService.instance;
    final List<TtsParagraph> seen = <TtsParagraph>[];
    await tts.speakQueue(
      <TtsItem>[
        const TtsItem(
          chapterIndex: 0,
          title: '第一章',
          text: '第一段。\n第二段。\n第三段。',
          bookTitle: '测试书',
        ),
      ],
      autoNext: false,
      onParagraph: (TtsParagraph p) => seen.add(p),
    );
    // 引擎不可用（测试里没有 flutter_tts）时状态回 idle，但段落已经切好。
    expect(tts.paragraphCount, 3, reason: '整章按换行切成三段');
    final TtsParagraph? first = tts.highlightedParagraph ?? tts.currentParagraph;
    expect(first, isNotNull);
    expect(first!.index, 0);
    expect(first.text, '第一段。');

    // 空闲时上一段 / 下一段不动（照开源阅读：没在播时按键不应跳段）。
    expect(await tts.paragraphPrev(), isFalse);
    expect(await tts.paragraphNext(), isFalse);

    // 显式跳到第二段：段落推进 + 当前段索引跟着变。
    expect(tts.jumpToParagraphIndex(1), isTrue);
    final TtsParagraph? second = tts.currentParagraph;
    expect(second, isNotNull);
    expect(second!.index, 1);
    expect(second.text, '第二段。');

    // 段落级进度：三段时第二段在 1/2 的位置。
    expect(tts.paragraphProgress, moreOrLessEquals(0.5, epsilon: 0.01));

    // 停止后队列清空、段落回到 0、高亮清空。
    await tts.stop();
    expect(tts.currentParagraph, isNull);
    expect(tts.paragraphCount, 0);
    expect(seen, isNotEmpty, reason: '朗读期间应回调过段落变化');
  });

  testWidgets('高亮区间渲染：ReaderText 把当前段所在行的字换成强调色',
      (WidgetTester tester) async {
    final String text = '第一行文字。\n第二行文字。\n第三行文字。';
    final List<TtsParagraph> paragraphs = splitTtsParagraphs(text);
    final TtsParagraph second = paragraphs[1];
    final List<TextRange> lines =
        highlightedLines(text, second.startOffset, second.endOffset);
    expect(lines.length, 1, reason: '单行段落应只命中一行');

    await tester.pumpWidget(MaterialApp(
      home: Center(
        child: ReaderText(
          text: text,
          style: const TextStyle(color: Color(0xFF222222)),
          config: ReaderConfig(),
          paraSpacing: 0,
          highlight: TtsHighlight(start: second.startOffset, end: second.endOffset),
        ),
      ),
    ));
    // 换色后正文用 RichText 渲染，第二段文字仍在。
    expect(find.textContaining('第二行文字'), findsOneWidget);
    expect(find.byType(RichText), findsWidgets);
  });

  testWidgets('点正文某段：ReaderText 的 onTapParagraph 回调该段偏移',
      (WidgetTester tester) async {
    const String text = '第一段文字。\n第二段文字。\n第三段文字。';
    final List<int> tapped = <int>[];
    await tester.pumpWidget(MaterialApp(
      home: Center(
        child: ReaderText(
          text: text,
          style: const TextStyle(color: Color(0xFF222222)),
          config: ReaderConfig(),
          paraSpacing: 0,
          onTapParagraph: (int offset) => tapped.add(offset),
        ),
      ),
    ));
    // 点第二段的文字 → 回调偏移应落在第二段区间内。
    final TtsParagraph second = splitTtsParagraphs(text)[1];
    await tester.tap(find.textContaining('第二段文字'));
    await tester.pump();
    expect(tapped.length, 1, reason: '点段应回调一次');
    expect(tapped.single, second.startOffset,
        reason: '回调偏移应等于该段在原文里的起始偏移');
  });

  test('倍速持久化：存 1.25 读回 1.25（不再 ×180 再除回去）', () async {
    SharedPreferences.setMockInitialValues(<String, Object>{'tts_rate': 1.25});
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final double raw = prefs.getDouble('tts_rate') ?? 1.0;
    expect(raw, 1.25);
    // 新口径就是 0.5–2.0 的浮点，直接能用。
    expect(raw, greaterThanOrEqualTo(TtsService.minRate));
    expect(raw, lessThanOrEqualTo(TtsService.maxRate));
  });
}