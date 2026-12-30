import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';
import 'package:daily_books/local/local_client.dart';
import 'package:daily_books/rust/native_bridge.dart';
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

/// 假引擎：只实现「检测更新」用到的 app.check_update。
class _FakeBridge extends NativeBridge {
  _FakeBridge({this.hasUpdate = false}) {
    available = true;
    info = <String, dynamic>{'version': '3.2.0'};
  }

  final bool hasUpdate;
  final List<String> calls = <String>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(method);
    if (method == 'app.check_update') {
      return <String, dynamic>{
        'ok': true,
        'current': '3.2.0',
        'latest': hasUpdate ? '9.9.9' : '3.2.0',
        'has_update': hasUpdate,
        'url': 'https://github.com/NeoHou-sudo/daily-books/releases',
        'apk_url': '',
        'notes': '修了几个问题',
      };
    }
    return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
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
    // 「我的阅读」分组在最上面，先断言（滚下去之后离屏会被回收）。
    expect(find.text('我的阅读'), findsOneWidget);
    expect(find.text('阅读生涯'), findsOneWidget);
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
    expect(find.text('Z-Library 与隐私'), findsOneWidget);
    expect(find.text('大模型'), findsOneWidget);
    expect(find.text('书源管理'), findsOneWidget);
    // 引擎不可用时，Z-Library 与大模型的副标题给出中文提示。
    expect(find.text('需要本机引擎'), findsNWidgets(2));

    // 新增入口：检测更新 / 给作者点个 Star（在「关于」下面）。
    await tester.dragUntilVisible(
      find.text('给作者点个 Star'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    expect(find.text('检测更新'), findsOneWidget);
    expect(find.text('给作者点个 Star'), findsOneWidget);
  });

  testWidgets('检测更新：有新版弹窗，无新版提示已是最新', (WidgetTester tester) async {
    await tester.pumpWidget(_app(SettingsScreen(
      client: _client(),
      bridge: _FakeBridge(hasUpdate: true),
    )));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.text('检测更新'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('检测更新'));
    await tester.pumpAndSettle();
    expect(find.text('发现新版本 v9.9.9'), findsOneWidget);
    expect(find.text('去下载'), findsOneWidget);
    await tester.tap(find.text('以后再说'));
    await tester.pumpAndSettle();

    await tester.pumpWidget(_app(SettingsScreen(
      client: _client(),
      bridge: _FakeBridge(hasUpdate: false),
    )));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.text('检测更新'),
      find.byType(ListView),
      const Offset(0, -500),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('检测更新'));
    await tester.pumpAndSettle();
    expect(find.text('已经是最新版本 v3.2.0'), findsOneWidget);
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
    // v3.5 起这句改成「配好并启用服务商后，生成书单时会在后台用大模型写推荐理由」。
    expect(find.textContaining('生成书单时会在后台用大模型写推荐理由'), findsOneWidget);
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

    // v3.11 AC6：版本读引擎（拿不到显示 3.14.0），许可证改 GPL-3.0。
    expect(find.textContaining('每日书单 App 3.14.0'), findsOneWidget);
    expect(find.text('开源许可'), findsOneWidget);
    await tester.tap(find.text('开源许可'));
    await tester.pumpAndSettle();
    expect(find.textContaining('GPL-3.0'), findsOneWidget);
  });

  testWidgets('数据页渲染本机数据与推荐设置', (WidgetTester tester) async {
    await tester.pumpWidget(_app(DataPage(client: _client())));
    await tester.pumpAndSettle();

    expect(find.text('数据'), findsOneWidget);
    expect(find.text('推荐设置'), findsOneWidget);
    // v3.14：数据页新增「配置文件」卡片，下面的卡片要往下滑才进视野。
    await tester.dragUntilVisible(
      find.text('口味模型'),
      find.byType(ListView),
      const Offset(0, -400),
    );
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