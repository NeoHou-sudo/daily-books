import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/bookshelf_screen.dart';
import 'package:daily_books/screens/reader_prefs_screen.dart';
import 'package:daily_books/screens/reader_screen.dart';
import 'package:daily_books/screens/sources_screen.dart';
import 'package:daily_books/theme/app_prefs.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// v3.12 AC5：排查出的小毛病 —— 书架「书籍详情」分组/来源、听书开关、
/// 空剪贴板提示、阅读体验「本地书用开源阅读阅读」开关。
///
/// 全部用手机尺寸画布（360×800dp）渲染。
void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  void usePhoneSurface(WidgetTester tester) {
    tester.view.physicalSize = const Size(360, 800);
    tester.view.devicePixelRatio = 1.0;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
  }

  // ---------------------------------------------------------------- 书籍详情

  group('书架长按「书籍详情」', () {
    testWidgets('本地文件：分组读 group_name，来源显示「本地文件」',
        (WidgetTester tester) async {
      usePhoneSurface(tester);
      final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 1,
          'title': '《本地书》',
          'author': '某作者',
          'format': 'txt',
          'status': 'reading',
          'group_name': '在读',
          'file_path': '/sdcard/books/本地书.txt',
          'source_id': '',
          'progress': 0.5,
        },
      ]);
      await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));

      await _openBookInfo(tester, '《本地书》');

      expect(find.text('分组：在读'), findsOneWidget);
      expect(find.text('来源：本地文件'), findsOneWidget);
      expect(find.text('文件：/sdcard/books/本地书.txt'), findsOneWidget);
    });

    testWidgets('在线书源：来源显示「在线书源」', (WidgetTester tester) async {
      usePhoneSurface(tester);
      final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 2,
          'title': '《在线书》',
          'author': '',
          'format': 'online',
          'status': 'want',
          'group_name': '想读',
          'file_path': '',
          'source_id': 'src1',
          'source_url': 'https://example.com/book/2',
          'progress': 0.0,
        },
      ]);
      await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));

      await _openBookInfo(tester, '《在线书》');

      expect(find.text('分组：想读'), findsOneWidget);
      expect(find.text('来源：在线书源'), findsOneWidget);
    });

    testWidgets('没下载也没书源：来源显示「未下载」', (WidgetTester tester) async {
      usePhoneSurface(tester);
      final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 3,
          'title': '《没下载》',
          'author': '',
          'format': '',
          'status': 'want',
          'group_name': '',
          'file_path': '',
          'source_id': '',
          'progress': 0.0,
        },
      ]);
      await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
      await tester.pump();
      await tester.pump(const Duration(seconds: 1));

      await _openBookInfo(tester, '《没下载》');

      expect(find.text('分组：默认'), findsOneWidget);
      expect(find.text('来源：未下载'), findsOneWidget);
    });
  });

  // ---------------------------------------------------------------- 听书开关

  group('「启用听书」开关控制阅读页听书入口', () {
    testWidgets('关掉（tts_enabled=false）→ 阅读页不显示听书入口',
        (WidgetTester tester) async {
      usePhoneSurface(tester);
      final FakeReaderBridge bridge = FakeReaderBridge(ttsEnabled: false);
      await tester.pumpWidget(_readerApp(ReaderScreen(
        bridge: bridge,
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/1',
        chapter: 0,
      )));
      await tester.pumpAndSettle();
      // 点屏幕中央唤出工具栏（默认九宫格中中是「菜单」）。
      await tester.tapAt(const Offset(180, 320));
      await tester.pumpAndSettle();
      expect(find.text('听书'), findsNothing);
    });

    testWidgets('打开（tts_enabled=true）→ 阅读页显示听书入口',
        (WidgetTester tester) async {
      usePhoneSurface(tester);
      final FakeReaderBridge bridge = FakeReaderBridge(ttsEnabled: true);
      await tester.pumpWidget(_readerApp(ReaderScreen(
        bridge: bridge,
        sourceId: 'src1',
        bookUrl: 'https://example.com/book/1',
        chapter: 0,
      )));
      await tester.pumpAndSettle();
      await tester.tapAt(const Offset(180, 320));
      await tester.pumpAndSettle();
      expect(find.text('听书'), findsOneWidget);
    });
  });

  // ---------------------------------------------------------------- 空剪贴板

  group('书源「从剪贴板粘贴」', () {
    testWidgets('剪贴板为空 → 提示「剪贴板里没有内容」', (WidgetTester tester) async {
      usePhoneSurface(tester);
      // 剪贴板在测试环境没有默认实现（invokeMethod 会抛 MissingPluginException），
      // 这里给平台通道挂一个「返回空文本」的桩，模拟空剪贴板。
      tester.binding.defaultBinaryMessenger.setMockMethodCallHandler(
        SystemChannels.platform,
        (MethodCall call) async {
          if (call.method == 'Clipboard.getData') {
            return <String, Object?>{'text': ''};
          }
          return null;
        },
      );
      addTearDown(() => tester.binding.defaultBinaryMessenger
          .setMockMethodCallHandler(SystemChannels.platform, null));

      final FakeSourcesBridge bridge = FakeSourcesBridge();
      await tester.pumpWidget(MaterialApp(home: SourcesScreen(bridge: bridge)));
      await tester.pumpAndSettle();

      await tester.tap(find.text('粘贴 JSON'));
      await tester.pumpAndSettle();
      expect(find.text('粘贴书源 JSON'), findsOneWidget);

      await tester.tap(find.text('从剪贴板粘贴'));
      await tester.pumpAndSettle();
      expect(find.text('剪贴板里没有内容'), findsOneWidget);
    });
  });

  // ---------------------------------------------------------------- 阅读器开关

  group('阅读体验「本地书用开源阅读阅读」开关', () {
    testWidgets('默认开；关掉后偏好 reader.legado_embed 写 false',
        (WidgetTester tester) async {
      usePhoneSurface(tester);
      await tester.pumpWidget(_prefsApp(const ReaderPrefsPage()));
      await tester.pumpAndSettle();

      final Finder tile = find.text('本地书用开源阅读阅读');
      expect(tile, findsOneWidget);

      final SharedPreferences prefs = await SharedPreferences.getInstance();
      expect(prefs.getBool('reader.legado_embed') ?? true, isTrue);

      await tester.tap(tile);
      await tester.pumpAndSettle();
      expect(prefs.getBool('reader.legado_embed'), isFalse);

      // 再开回来。
      await tester.tap(find.text('本地书用开源阅读阅读'));
      await tester.pumpAndSettle();
      expect(prefs.getBool('reader.legado_embed'), isTrue);
    });
  });
}

/// 长按书架条目 → 底部菜单 → 点「书籍详情」。
Future<void> _openBookInfo(WidgetTester tester, String title) async {
  await tester.longPress(find.text(title).first, warnIfMissed: false);
  await tester.pumpAndSettle();
  await tester.tap(find.text('书籍详情'), warnIfMissed: false);
  await tester.pumpAndSettle();
}

/// 阅读器测试外壳（手机尺寸）。
Widget _readerApp(ReaderScreen screen) {
  return MaterialApp(
    home: SizedBox(
      width: 360,
      height: 640,
      child: MediaQuery(
        data: const MediaQueryData(size: Size(360, 640)),
        child: screen,
      ),
    ),
  );
}

/// 阅读体验页测试外壳（挂 AppPrefsScope）。
Widget _prefsApp(Widget page) {
  return MaterialApp(
    home: FutureBuilder<AppPrefs>(
      future: AppPrefs.load(),
      builder: (BuildContext context, AsyncSnapshot<AppPrefs> snapshot) {
        final AppPrefs? prefs = snapshot.data;
        if (prefs == null) return const SizedBox.shrink();
        return AppPrefsScope(prefs: prefs, child: page);
      },
    ),
  );
}

/// 假引擎（书架）：只回书架列表与分组，够「书籍详情」弹窗用。
class FakeShelfBridge extends NativeBridge {
  FakeShelfBridge({this.items = const <Map<String, dynamic>>[]}) {
    available = true;
  }

  final List<Map<String, dynamic>> items;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{
          'ok': true,
          'items': items,
          'total': items.length,
        };
      case 'bookshelf.groups':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'stats.lifetime':
        return <String, dynamic>{'ok': true};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 假引擎（阅读器）：`settings.get` 可配置 tts_enabled，章节接口按桩返回。
class FakeReaderBridge extends NativeBridge {
  FakeReaderBridge({required this.ttsEnabled}) {
    available = true;
  }

  final bool ttsEnabled;

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'settings.get':
        return <String, dynamic>{
          'ok': true,
          'settings': <String, dynamic>{'tts_enabled': ttsEnabled},
        };
      case 'sources.content':
        final int index = params['chapter_index'] is int
            ? params['chapter_index'] as int
            : 0;
        return <String, dynamic>{
          'ok': true,
          'chapter_index': index,
          'title': '第 ${index + 1} 章',
          'content': '这是第 ${index + 1} 章的正文。',
          'next_url': '',
        };
      case 'sources.book_info':
        return <String, dynamic>{
          'ok': true,
          'book': <String, dynamic>{'title': '测试书', 'total_chapters': 3},
        };
      case 'sources.toc':
        return <String, dynamic>{
          'ok': true,
          'chapters': <Map<String, dynamic>>[
            for (int i = 0; i < 3; i++)
              <String, dynamic>{'index': i, 'title': '第 ${i + 1} 章'},
          ],
        };
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Map<String, dynamic>>[]};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

/// 假引擎（书源）：列表为空。
class FakeSourcesBridge extends NativeBridge {
  FakeSourcesBridge() {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'sources.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}
