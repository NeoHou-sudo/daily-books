import 'dart:ui' show Color;

import 'package:daily_books/reader/page_turn.dart';
import 'package:daily_books/reader/reader_settings_sheet.dart' show parseHexColor;
import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

void main() {
  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  test('空存储读取返回全部默认值', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReaderConfig config = ReaderConfig.fromPrefs(prefs);

    expect(config.pageTurn, ReaderPageTurn.cover);
    expect(config.fontSize, 18);
    expect(config.lineHeight, 1.8);
    expect(config.marginLeft, 20);
    expect(config.marginRight, 20);
    expect(config.marginTop, 12);
    expect(config.marginBottom, 12);
    expect(config.alignment, ReaderAlign.left);
    expect(config.firstLineIndent, 0);
    expect(config.tapMode, ReaderTapMode.page);
    expect(config.autoSpeed, 3.0);
    expect(config.orientation, ReaderOrientation.auto);
    expect(config.immersive, isTrue);
    expect(config.volumeKey, isTrue);
    expect(config.useCustomBackground, isFalse);
    expect(config.useCustomForeground, isFalse);
  });

  test('设置持久化：写入后重新读取值一致', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReaderConfig source = ReaderConfig.fromPrefs(prefs);
    final ReaderConfig edited = ReaderConfig(
      pageTurn: ReaderPageTurn.fade,
      fontId: 'sans',
      paletteId: 'sepia',
      fontSize: 24,
      lineHeight: 2.2,
      paragraphSpacing: 18,
      marginTop: 30,
      marginBottom: 20,
      marginLeft: 28,
      marginRight: 24,
      alignment: ReaderAlign.justify,
      firstLineIndent: 2,
      lightMode: ReaderLightMode.overlay,
      brightness: 0.3,
      tapMode: ReaderTapMode.scroll,
      autoSpeed: 12,
      orientation: ReaderOrientation.landscape,
      immersive: false,
      volumeKey: false,
    );

    await edited.persist(prefs);

    final ReaderConfig reloaded = ReaderConfig.fromPrefs(prefs);
    expect(reloaded.pageTurn, ReaderPageTurn.fade);
    expect(reloaded.fontId, 'sans');
    expect(reloaded.paletteId, 'sepia');
    expect(reloaded.fontSize, 24);
    expect(reloaded.lineHeight, 2.2);
    expect(reloaded.paragraphSpacing, 18);
    expect(reloaded.marginTop, 30);
    expect(reloaded.marginBottom, 20);
    expect(reloaded.marginLeft, 28);
    expect(reloaded.marginRight, 24);
    expect(reloaded.alignment, ReaderAlign.justify);
    expect(reloaded.firstLineIndent, 2);
    expect(reloaded.lightMode, ReaderLightMode.overlay);
    expect(reloaded.brightness, 0.3);
    expect(reloaded.tapMode, ReaderTapMode.scroll);
    expect(reloaded.autoSpeed, 12);
    expect(reloaded.orientation, ReaderOrientation.landscape);
    expect(reloaded.immersive, isFalse);
    expect(reloaded.volumeKey, isFalse);

    // 读取旧配置不受新写入影响（读取路径独立）。
    expect(source.fontSize, 18, reason: '读取旧配置不应被新写入影响');
  });

  test('非法值写入后读取被收敛到合法区间', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    await prefs.setDouble(kFontSize, 999);
    await prefs.setDouble(kLineHeight, 0.1);
    await prefs.setDouble(kAutoSpeed, -3);
    await prefs.setInt(kFirstLineIndent, 99);
    await prefs.setDouble(kMarginLeft, -5);

    final ReaderConfig config = ReaderConfig.fromPrefs(prefs);
    expect(config.fontSize, ReaderConfig.maxFontSize);
    expect(config.lineHeight, ReaderConfig.minLineHeight);
    expect(config.autoSpeed, ReaderConfig.minAutoSpeed);
    expect(config.firstLineIndent, 10);
    expect(config.marginLeft, 0);
  });

  test('引擎设置（settings.get）只填充未本地保存的项', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReaderConfig fromEngine = ReaderConfig.fromSettings(<String, dynamic>{
      'reader_theme': 'dark',
      'reader_font_size': 21,
      'reader_line_height': 2.0,
    });
    expect(fromEngine.paletteId, 'dark');
    expect(fromEngine.fontSize, 21);
    expect(fromEngine.lineHeight, 2.0);

    await prefs.setDouble(kFontSize, 26);
    final ReaderConfig fromPrefs = ReaderConfig.fromPrefs(prefs);
    expect(fromPrefs.fontSize, 26);
  });

  test('翻页方式与点击模式按 id 解析并兜底', () {
    expect(ReaderPageTurn.byId('scroll'), ReaderPageTurn.scroll);
    expect(ReaderPageTurn.byId('swipe').usesScroll, isFalse);
    expect(ReaderPageTurn.byId('scroll').usesScroll, isTrue);
    expect(ReaderPageTurn.byId('unknown'), ReaderPageTurn.cover);
    expect(ReaderPageTurn.byId(null), ReaderPageTurn.cover);
    expect(ReaderTapMode.byId('scroll'), ReaderTapMode.scroll);
    expect(ReaderTapMode.byId('whatever'), ReaderTapMode.page);
    expect(ReaderAlign.byId('justify'), ReaderAlign.justify);
    expect(ReaderAlign.byId('nope'), ReaderAlign.left);
    expect(ReaderOrientation.byId('landscape'), ReaderOrientation.landscape);
    expect(ReaderLightMode.byId('overlay'), ReaderLightMode.overlay);
  });

  test('背景与字体预置项可取值，未知 id 回退到首个', () {
    expect(readerPaletteById('sepia').id, 'sepia');
    expect(readerPaletteById('nope').id, readerPalettes.first.id);
    expect(readerFontById('serif').label, contains('衬线'));
    expect(readerFontById('nope').id, readerFonts.first.id);
    expect(readerPalettes.length, greaterThanOrEqualTo(5));
  });

  test('copyWithBackground 只改背景，其余配色不变', () {
    final ReaderPalette base = readerPaletteById('warm');
    final ReaderPalette custom = base.copyWithBackground(const Color(0xFF123456));
    expect(custom.background, const Color(0xFF123456));
    expect(custom.foreground, base.foreground);
    expect(custom.hexBackground, '#123456');
    expect(custom.id, base.id);
  });

  test('自定义颜色开关跟随读写', () {
    final ReaderConfig config = ReaderConfig()
      ..customBg = 'AABBCC'
      ..customFg = '112233';
    expect(config.useCustomBackground, isTrue);
    expect(config.useCustomForeground, isTrue);
    config.customBg = '';
    expect(config.useCustomBackground, isFalse);
  });

  test('十六进制颜色解析', () {
    expect(parseHexColor('#123456'), const Color(0xFF123456));
    expect(parseHexColor(' 123456 '), const Color(0xFF123456));
    expect(parseHexColor('123456'), const Color(0xFF123456));
    expect(parseHexColor('#12345'), isNull);
    expect(parseHexColor('zzzzzz'), isNull);
    expect(parseHexColor(''), isNull);
    expect(parseHexColor(null), isNull);
  });

  test('段落拆分去掉空行', () {
    const String text = '第一段\n\n第二段\n\n\n第三段';
    final List<String> paragraphs = splitParagraphs(text);
    expect(paragraphs.length, 3);
    expect(paragraphs.first, '第一段');
    expect(paragraphs.last, '第三段');
  });

  test('ReaderConfig 默认构造与 fromPrefs 读取一致', () async {
    final SharedPreferences prefs = await SharedPreferences.getInstance();
    final ReaderConfig a = ReaderConfig();
    final ReaderConfig b = ReaderConfig.fromPrefs(prefs);
    expect(a.fontSize, b.fontSize);
    expect(a.pageTurn, b.pageTurn);
    expect(a.tapMode, b.tapMode);
  });

  test('夜间判定：只有夜间黑 / 纯黑算夜间', () {
    for (final ReaderPalette palette in readerPalettes) {
      final bool expected = palette.id == 'dark' || palette.id == 'pure_black';
      expect(palette.isDark, expected, reason: palette.id);
    }
  });
}
