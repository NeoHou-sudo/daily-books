import 'package:daily_books/reader/epub_pdf_view.dart';
import 'package:daily_books/reader/replace_rules.dart';
import 'package:flutter_test/flutter_test.dart';

ReplaceRule _rule({
  String pattern = 'crimestop',
  String replacement = 'STOPTHINK',
  String scope = '',
  String excludeScope = '',
  bool isRegex = false,
  bool scopeTitle = false,
  bool scopeContent = true,
}) =>
    ReplaceRule(
      id: 'r1',
      name: '测试',
      pattern: pattern,
      replacement: replacement,
      isRegex: isRegex,
      scope: scope,
      excludeScope: excludeScope,
      scopeTitle: scopeTitle,
      scopeContent: scopeContent,
    );

void main() {
  group('v3.14 自带阅读器替换范围与统一阅读器一致', () {
    test('作用范围填书名（书名带冒号、文件名是下划线）也能命中', () async {
      final ReplaceResult r = await applyReplaceRules(
        'crimestop 是思想罪',
        <ReplaceRule>[_rule(scope: '《安定此心》：我的人生故事')],
        bookKey: '/data/user/0/com.neo.dailybooks/files/downloads/安定此心_我的人生故事.epub',
        title: '《安定此心》：我的人生故事',
      );
      expect(r.text, 'STOPTHINK 是思想罪');
      expect(r.skipped, isEmpty);
    });

    test('作用范围只填书名时，其它书不生效', () async {
      final ReplaceResult r = await applyReplaceRules(
        'crimestop',
        <ReplaceRule>[_rule(scope: '《安定此心》：我的人生故事')],
        bookKey: '/x/1984.epub',
        title: '1984',
      );
      expect(r.text, 'crimestop');
      expect(r.skipped, contains('r1'));
    });

    test('排除范围填书名也按归一化匹配', () async {
      final ReplaceResult r = await applyReplaceRules(
        'crimestop',
        <ReplaceRule>[_rule(excludeScope: '1984')],
        bookKey: '/x/1984.epub',
        title: '1984',
      );
      expect(r.text, 'crimestop');
    });

    test('标题规则只在标题文本上生效', () async {
      final ReplaceResult body = await applyReplaceRules(
        'crimestop',
        <ReplaceRule>[_rule(scopeTitle: true, scopeContent: false)],
        bookKey: '/x/1984.epub',
        title: '1984',
      );
      expect(body.text, 'crimestop');
      final ReplaceResult title = await applyReplaceRules(
        'crimestop',
        <ReplaceRule>[_rule(scopeTitle: true, scopeContent: false)],
        bookKey: '/x/1984.epub',
        title: '1984',
        isTitle: true,
      );
      expect(title.text, 'STOPTHINK');
    });
  });

  group('v3.14 保存规则时的提醒（只提醒不拦截）', () {
    test('HTML 转义写法会提醒', () {
      final List<String> hints = replaceRuleHints(_rule(pattern: 'a&nbsp;b'));
      expect(hints.any((String h) => h.contains('&nbsp;')), isTrue);
    });

    test('带 HTML 标签会提醒', () {
      final List<String> hints = replaceRuleHints(_rule(pattern: '<b>广告</b>'));
      expect(hints.any((String h) => h.contains('<')), isTrue);
    });

    test('跨行、首尾空白、大小写都会提醒', () {
      expect(replaceRuleHints(_rule(pattern: '第一行\n第二行')).any((String h) => h.contains('换行')), isTrue);
      expect(replaceRuleHints(_rule(pattern: ' 广告')).any((String h) => h.contains('首尾')), isTrue);
      expect(replaceRuleHints(_rule(pattern: 'Crimestop')).any((String h) => h.contains('大小写')), isTrue);
    });

    test('普通中文规则没有多余提醒', () {
      expect(replaceRuleHints(_rule(pattern: '免费阅读', replacement: '')), isEmpty);
    });
  });

  group('v3.14 EPUB 页面脚本：排版前替换 + 跨节点 + 规则变更重算', () {
    test('spine 内容钩子在第一次 display 之前注册（排版前替换）', () {
      final int spineHook = epubTemplateSource.indexOf('book.spine.hooks.content.register');
      final int firstDisplay = epubTemplateSource.indexOf('var first = initialCfi ? rendition.display(initialCfi)');
      expect(spineHook, greaterThan(0));
      expect(firstDisplay, greaterThan(0));
      expect(spineHook, lessThan(firstDisplay));
    });

    test('包含跨节点字面量替换与已缓存章节清理', () {
      expect(epubTemplateSource, contains('function applyCrossNodeLiteral'));
      expect(epubTemplateSource, contains('applyCrossNodeLiteral(doc)'));
      expect(epubTemplateSource, contains("cached[ci].unload()"));
      expect(epubTemplateSource, contains('book.spine && book.spine.spineItems'));
    });
  });
}
