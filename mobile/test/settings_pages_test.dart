import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';
import 'package:daily_books/local/local_client.dart';
import 'package:daily_books/screens/about_screen.dart';
import 'package:daily_books/screens/data_screen.dart';
import 'package:daily_books/screens/llm_screen.dart';
import 'package:daily_books/screens/reader_prefs_screen.dart';
import 'package:daily_books/screens/settings_screen.dart';
import 'package:daily_books/screens/zlib_screen.dart';
import 'package:daily_books/theme/app_prefs.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

/// 设置三级结构冒烟测试。
///
/// 覆盖两点：
/// 1. 一级目录的四个分组标题与四个二级入口都在；
/// 2. 五个二级页面在引擎不可用（bridge 为 null）时都能渲染，并给出
///    「需要本机引擎」提示而不是抛异常。
Widget _app(Widget page) {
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

LocalClient _client() => LocalClient(LocalEngine(_MemoryStore()));

class _MemoryStore implements StateStore {
  Map<String, dynamic>? _state;

  @override
  Map<String, dynamic>? load() => _state;

  @override
  void save(Map<String, dynamic> state) {
    _state = state;
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  setUp(() {
    SharedPreferences.setMockInitialValues(<String, Object>{});
  });

  testWidgets('设置首页是四个分组的一级目录', (WidgetTester tester) async {
    await tester.pumpWidget(_app(SettingsScreen(client: _client())));
    await tester.pumpAndSettle();

    expect(find.text('设置'), findsOneWidget);
    expect(find.text('阅读体验'), findsNWidgets(2));
    expect(find.text('内容与账号'), findsOneWidget);
    // 数据 / 关于 分组在首屏下方，向上滚动后再断言。
    await tester.dragUntilVisible(
      find.text('内容与账号'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    expect(find.text('数据'), findsNWidgets(2));
    expect(find.text('关于'), findsNWidgets(2));
    expect(find.text('Z-Library'), findsOneWidget);
    expect(find.text('大模型'), findsOneWidget);
    expect(find.text('书源管理'), findsOneWidget);
    // 引擎不可用时，Z-Library 与大模型的副标题给出中文提示。
    expect(find.text('需要本机引擎'), findsNWidgets(2));
  });

  testWidgets('Z-Library 页无引擎时显示提示而非崩溃', (WidgetTester tester) async {
    await tester.pumpWidget(_app(const ZlibraryScreen()));
    await tester.pumpAndSettle();

    expect(find.text('Z-Library'), findsOneWidget);
    expect(find.textContaining('需要本机引擎'), findsOneWidget);
    expect(find.text('账号状态'), findsOneWidget);
    expect(find.text('获取最新网址'), findsOneWidget);
    await tester.dragUntilVisible(
      find.text('搜索与下载'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    expect(find.text('搜索与下载'), findsOneWidget);
    await tester.dragUntilVisible(
      find.text('下载记录'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    expect(find.text('下载记录'), findsOneWidget);
  });

  testWidgets('大模型页无引擎时显示提示而非崩溃', (WidgetTester tester) async {
    await tester.pumpWidget(_app(const LlmScreen()));
    await tester.pumpAndSettle();

    expect(find.text('大模型'), findsOneWidget);
    expect(find.textContaining('推荐理由会由大模型生成'), findsOneWidget);
    expect(find.textContaining('需要本机引擎'), findsOneWidget);
    expect(find.text('还没有配置大模型服务商'), findsOneWidget);
  });

  testWidgets('阅读体验页渲染主题与字号控件', (WidgetTester tester) async {
    await tester.pumpWidget(_app(const ReaderPrefsPage()));
    await tester.pumpAndSettle();

    expect(find.text('阅读体验'), findsOneWidget);
    expect(find.text('外观与字体'), findsOneWidget);
    expect(find.text('正文字号'), findsOneWidget);
    expect(find.text('行距'), findsOneWidget);
    expect(find.text('字体'), findsOneWidget);
  });

  testWidgets('关于页渲染版本号与开源许可', (WidgetTester tester) async {
    await tester.pumpWidget(_app(const AboutPage()));
    await tester.pumpAndSettle();

    expect(find.textContaining('每日书单 App 3.0.0'), findsOneWidget);
    expect(find.text('开源许可'), findsOneWidget);
  });

  testWidgets('数据页渲染本机数据与推荐设置', (WidgetTester tester) async {
    await tester.pumpWidget(_app(DataPage(client: _client())));
    await tester.pumpAndSettle();

    expect(find.text('数据'), findsOneWidget);
    expect(find.text('推荐设置'), findsOneWidget);
    expect(find.text('口味模型'), findsOneWidget);
    await tester.dragUntilVisible(
      find.text('WebDAV 备份'),
      find.byType(ListView),
      const Offset(0, -600),
    );
    await tester.pumpAndSettle();
    expect(find.text('WebDAV 备份'), findsOneWidget);
    expect(find.text('本地备份'), findsOneWidget);
  });
}