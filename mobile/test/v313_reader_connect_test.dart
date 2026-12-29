import 'dart:io';

import 'package:daily_books/reader/epub_pdf_view.dart';
import 'package:daily_books/reader/legado_channel.dart';
import 'package:daily_books/reader/reader_settings_sheet.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:daily_books/reader/replace_rules.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:path_provider_platform_interface/path_provider_platform_interface.dart';
import 'package:shared_preferences/shared_preferences.dart';

const MethodChannel _fakeChannel = MethodChannel('dailybooks/legado');

/// v3.13 AC1–AC10：替换范围归一化 / 桥接新方法 / 整本搜索解析 / 字体反向同步。
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  group('AC2：作用范围归一化（rulesForBook）', () {
    test('作用范围填开源阅读拷贝路径，书架里的源路径是临时路径 → 仍命中', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(
            id: 'r1',
            pattern: 'a',
            scope: '/data/user/0/com.neo.dailybooks/app_flutter/legado/三体.txt',
            scopeContent: true,
          ),
        ],
      );
      expect(
        store.rulesForBook(
          bookKey: '/data/user/0/com.neo.dailybooks/cache/import_1730000000000_三体.txt',
          title: '三体',
        ),
        hasLength(1),
      );
      expect(store.rulesForBook(bookKey: '/tmp/别的.txt', title: '别的书'), isEmpty);
    });

    test('作用范围是旧的导入临时路径（带时间戳），书重导入换了时间戳 → 仍命中', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(
            id: 'r1',
            pattern: 'a',
            scope: '/data/user/0/com.neo.dailybooks/cache/import_111_三体.txt',
            scopeContent: true,
          ),
        ],
      );
      expect(
        store.rulesForBook(
          bookKey: '/data/user/0/com.neo.dailybooks/cache/import_222_三体.txt',
          title: '三体',
        ),
        hasLength(1),
      );
    });

    test('作用范围填书名（不带扩展名）→ 命中', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[ReplaceRule(id: 'r1', pattern: 'a', scope: '三体', scopeContent: true)],
      );
      expect(
        store.rulesForBook(bookKey: '/x/三体.txt', title: '三体'),
        hasLength(1),
      );
    });

    test('书名本身以 import_ 开头也不会被误伤', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(id: 'r1', pattern: 'a', scope: 'import_42_怪书.txt', scopeContent: true),
        ],
      );
      expect(
        store.rulesForBook(bookKey: '/data/legado/import_42_怪书.txt', title: 'import_42_怪书'),
        hasLength(1),
      );
    });

    test('排除范围同样按归一化匹配', () {
      final ReplaceRuleStore store = ReplaceRuleStore(
        rules: <ReplaceRule>[
          ReplaceRule(
            id: 'r1',
            pattern: 'a',
            excludeScope: '/cache/import_9_三体.txt',
            scopeContent: true,
          ),
        ],
      );
      expect(
        store.rulesForBook(bookKey: '/cache/import_8_三体.txt', title: '三体'),
        isEmpty,
      );
    });
  });

  group('AC7/AC8 桥接通道：readerConfig / getReadTime / getFont / getReplaceMode', () {
    test('openBook 把 readerConfig 的各项原样传过去；没有就不传', () async {
      final File tmp = File('${Directory.systemTemp.path}/v313_probe.txt');
      await tmp.writeAsString('正文');
      try {
        Map<Object?, Object?>? seen;
        _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
          if (call.method == 'openBook') seen = call.arguments as Map<Object?, Object?>;
          return null;
        });
        await LegadoBridge(_fakeChannel).openBook(
          path: tmp.path,
          fileName: 'v313_probe.txt',
          readerConfig: <String, dynamic>{
            'textSize': 19.0,
            'lineHeight': 1.8,
            'pageTurn': 'scroll',
            'textColor': '#112233',
            'backgroundColor': '#F0E6D2',
            'ttsRate': 1.2,
            'fontPath': '/fonts/a.ttf',
          },
        );
        expect(seen, isNotNull);
        expect(seen!['textSize'], 19.0);
        expect(seen!['lineHeight'], 1.8);
        expect(seen!['pageTurn'], 'scroll');
        expect(seen!['textColor'], '#112233');
        expect(seen!['backgroundColor'], '#F0E6D2');
        expect(seen!['ttsRate'], 1.2);
        expect(seen!['fontPath'], '/fonts/a.ttf');
      } finally {
        _fakeChannel.setMockMethodCallHandler(null);
        if (await tmp.exists()) await tmp.delete();
      }
    });

    test('readerConfig 里值为 null 的项不传给原生侧', () async {
      final File tmp = File('${Directory.systemTemp.path}/v313_probe2.txt');
      await tmp.writeAsString('正文');
      try {
        Map<Object?, Object?>? seen;
        _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
          if (call.method == 'openBook') seen = call.arguments as Map<Object?, Object?>;
          return null;
        });
        await LegadoBridge(_fakeChannel).openBook(
          path: tmp.path,
          fileName: 'v313_probe2.txt',
          readerConfig: <String, dynamic>{'textSize': 18.0, 'fontPath': null},
        );
        expect(seen!.containsKey('fontPath'), isFalse);
        expect(seen!['textSize'], 18.0);
      } finally {
        _fakeChannel.setMockMethodCallHandler(null);
        if (await tmp.exists()) await tmp.delete();
      }
    });

    test('getReadTime 返回开源阅读的累计毫秒与书名作者', () async {
      _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
        if (call.method == 'getReadTime') {
          return <String, Object>{
            'readTimeMs': 123456,
            'lastRead': 1700000000000,
            'bookName': '三体',
            'author': '刘慈欣',
          };
        }
        return null;
      });
      addTearDown(() => _fakeChannel.setMockMethodCallHandler(null));
      final Map<String, Object>? t = await LegadoBridge(_fakeChannel).getReadTime('/x/三体.txt');
      expect(t, isNotNull);
      expect(t!['readTimeMs'], 123456);
      expect(t['bookName'], '三体');
      expect(t['author'], '刘慈欣');
    });

    test('getFont / getReplaceMode 透传原生返回值', () async {
      _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
        if (call.method == 'getFont') {
          return <String, Object>{'path': '/fonts/a.ttf', 'exists': true};
        }
        if (call.method == 'getReplaceMode') return true;
        return null;
      });
      addTearDown(() => _fakeChannel.setMockMethodCallHandler(null));
      final Map<String, Object>? f = await LegadoBridge(_fakeChannel).getFont();
      expect(f!['path'], '/fonts/a.ttf');
      expect(await LegadoBridge(_fakeChannel).getReplaceMode(), isTrue);
    });
  });

  group('AC10：整本搜索结果解析', () {
    test('PDF 命中带页码，EPUB 命中带 href 与章节序号', () {
      final List<ReaderSearchHit> pdf = parseSearchHits(
        '[{"index":3,"snippet":"…关键词…","page":7}]',
      );
      expect(pdf.single.page, 7);
      expect(pdf.single.chapter, -1);
      final List<ReaderSearchHit> epub = parseSearchHits(
        '[{"index":9,"snippet":"…关键词…","href":"chap2.xhtml","chapter":2,"title":"第 3 节"}]',
      );
      expect(epub.single.href, 'chap2.xhtml');
      expect(epub.single.chapter, 2);
      expect(epub.single.page, 0);
      expect(epub.single.chapterTitle, '第 3 节');
    });
  });

  group('AC7 反向：开源阅读字体同步到 App', () {
    test('开源阅读有字体、App 没选自定义字体 → 复制到 App 并设为当前字体', () async {
      final Directory tmp = await Directory.systemTemp.createTemp('v313_font');
      addTearDown(() => tmp.delete(recursive: true));
      final Directory support = Directory('${tmp.path}/support');
      await support.create();
      PathProviderPlatform.instance = _FakePathProvider(support.path);
      final File legadoFont = File('${tmp.path}/LegadoFont.ttf');
      await legadoFont.writeAsBytes(<int>[0, 1, 2, 3]);
      _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
        if (call.method == 'getFont') {
          return <String, Object>{'path': legadoFont.path, 'exists': true};
        }
        return null;
      });
      addTearDown(() => _fakeChannel.setMockMethodCallHandler(null));
      clearCustomFonts();
      SharedPreferences.setMockInitialValues(<String, Object>{ReaderPrefsKeys.kFontId: 'serif'});

      await syncFontFromLegado();

      expect(customFontPaths.containsKey('custom:legadofont'), isTrue);
      final SharedPreferences prefs = await SharedPreferences.getInstance();
      expect(prefs.getString(ReaderPrefsKeys.kFontId), 'custom:legadofont');
      expect(File('${support.path}/fonts/legadofont.ttf').existsSync(), isTrue);
      clearCustomFonts();
    });

    test('App 自己已经选了别的自定义字体 → 不被开源阅读覆盖', () async {
      final Directory tmp = await Directory.systemTemp.createTemp('v313_font2');
      addTearDown(() => tmp.delete(recursive: true));
      final Directory support = Directory('${tmp.path}/support');
      await support.create();
      PathProviderPlatform.instance = _FakePathProvider(support.path);
      final File legadoFont = File('${tmp.path}/LegadoFont.ttf');
      await legadoFont.writeAsBytes(<int>[0, 1, 2, 3]);
      _fakeChannel.setMockMethodCallHandler((MethodCall call) async {
        if (call.method == 'getFont') {
          return <String, Object>{'path': legadoFont.path, 'exists': true};
        }
        return null;
      });
      addTearDown(() => _fakeChannel.setMockMethodCallHandler(null));
      clearCustomFonts();
      SharedPreferences.setMockInitialValues(
        <String, Object>{ReaderPrefsKeys.kFontId: 'custom:myown'},
      );

      await syncFontFromLegado();

      final SharedPreferences prefs = await SharedPreferences.getInstance();
      expect(prefs.getString(ReaderPrefsKeys.kFontId), 'custom:myown');
      clearCustomFonts();
    });
  });
}

class _FakePathProvider extends PathProviderPlatform {
  _FakePathProvider(this.supportPath);

  final String supportPath;

  @override
  Future<String?> getApplicationSupportPath() async => supportPath;

  @override
  Future<String?> getTemporaryPath() async => supportPath;
}
