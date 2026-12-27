import 'dart:io';

import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';

import 'core/engine.dart';
import 'core/store.dart';
import 'data/bundle_migrator.dart';
import 'local/local_client.dart';
import 'rust/native_bridge.dart';
import 'screens/home_shell.dart';
import 'theme/app_prefs.dart';
import 'theme/app_theme.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();

  // 完全本地运行：数据存在 App 私有目录，不需要后端、不需要网络。
  final Directory dir = await getApplicationSupportDirectory();
  final File stateFile = File('${dir.path}/daily_books_state.json');
  final LocalEngine engine = LocalEngine(FileStateStore(stateFile));

  // 外观偏好（主题 / 字体 / 书架布局），读取失败用默认值，不阻塞启动。
  AppPrefs prefs;
  try {
    prefs = await AppPrefs.load();
  } catch (_) {
    prefs = await AppPrefs.load();
  }

  // v3 Rust 引擎（可选）：加载失败不影响旧书单 / 书库 / 设置。
  final NativeBridge bridge = NativeBridge();
  try {
    await bridge.init(dataHome: dir.path);
  } catch (_) {
    // init 内部已兜底；这里再保护一层，保证 App 一定能启动。
  }

  // v3 首次启动：把 v2 旧状态迁移进 Rust 引擎（幂等，失败不影响启动）。
  if (bridge.available) {
    try {
      await Migrator.migrateIfNeeded(bridge, stateFile);
    } catch (_) {
      // 迁移失败时保留旧数据与旧引擎，下次启动可重试。
    }
  }

  // 书库标签 / 书单优先读 Rust 引擎；引擎不可用时 LocalClient 自动回退本机引擎。
  final LocalClient client = LocalClient(engine, bridge);

  runApp(DailyBooksApp(client: client, bridge: bridge, prefs: prefs));
}

class DailyBooksApp extends StatefulWidget {
  const DailyBooksApp({
    super.key,
    required this.client,
    this.bridge,
    required this.prefs,
  });

  final LocalClient client;
  final NativeBridge? bridge;
  final AppPrefs prefs;

  @override
  State<DailyBooksApp> createState() => _DailyBooksAppState();
}

class _DailyBooksAppState extends State<DailyBooksApp>
    with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    // 系统深浅色切换时重建，让「跟随系统」真正生效。
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangePlatformBrightness() {
    if (mounted) setState(() {});
  }

  @override
  Widget build(BuildContext context) {
    final AppPrefs prefs = widget.prefs;
    final LocalClient client = widget.client;
    final NativeBridge? bridge = widget.bridge;
    return ListenableBuilder(
      listenable: prefs,
      builder: (BuildContext context, Widget? _) {
        final ThemeData light = buildAppTheme(
          brightness: Brightness.light,
          fontFamily: prefs.fontFamily,
          fontSize: prefs.fontSize,
          lineHeight: prefs.lineHeight,
        );
        final ThemeData dark = buildAppTheme(
          brightness: Brightness.dark,
          fontFamily: prefs.fontFamily,
          fontSize: prefs.fontSize,
          lineHeight: prefs.lineHeight,
        );
        // 直接按偏好 + 系统亮度算出当前是否深色，供写死颜色的组件使用。
        final Brightness platformBrightness =
            WidgetsBinding.instance.platformDispatcher.platformBrightness;
        kIsDark = switch (prefs.themeMode) {
          ThemeMode.dark => true,
          ThemeMode.light => false,
          ThemeMode.system => platformBrightness == Brightness.dark,
        };
        return MaterialApp(
          title: '每日书单',
          debugShowCheckedModeBanner: false,
          theme: light,
          darkTheme: dark,
          themeMode: prefs.themeMode,
          builder: (BuildContext context, Widget? child) {
            return AppPrefsScope(
              prefs: prefs,
              child: child ?? const SizedBox.shrink(),
            );
          },
          // 在真正应用主题的位置读取实际亮度，保证写死颜色的旧组件与主题一致。
          home: Builder(
            builder: (BuildContext themed) {
              kIsDark = Theme.of(themed).brightness == Brightness.dark;
              return HomeShell(client: client, bridge: bridge);
            },
          ),
        );
      },
    );
  }
}
