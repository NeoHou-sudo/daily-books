import 'dart:io';

import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'core/engine.dart';
import 'core/store.dart';
import 'config/config_store.dart';
import 'data/bundle_migrator.dart';
import 'local/local_client.dart';
import 'reader/reader_settings_sheet.dart' show loadSavedCustomFonts, syncFontFromLegado;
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

  // v3.14：统一配置文件。启动时先读 `dailybooks-config.json`（新装没有就去
  // `Android/data/com.neo.dailybooks/files/` 找一份），把里面的设置写回本机；
  // 没有文件时用当前设置生成一份。必须在外观偏好读取之前，保证读到的是配置文件里的值。
  try {
    final SharedPreferences sp = await SharedPreferences.getInstance();
    await ConfigStore.init(prefs: sp, bridge: bridge, dir: dir);
  } catch (_) {
    // 配置文件读写失败不影响启动。
  }

  // 外观偏好（主题 / 字体 / 书架布局），读取失败用默认值，不阻塞启动。
  AppPrefs prefs;
  try {
    prefs = await AppPrefs.load();
  } catch (_) {
    prefs = await AppPrefs.load();
  }

  // v3.13 AC6：启动时把上次导入的自定义字体重新注册（原来这个函数从没被调用，重启后会回退默认字体）。
  // v3.13 AC7：顺便把开源阅读里选的字体同步到 App（App 自己没选自定义字体时才采纳）。
  try {
    await loadSavedCustomFonts();
    await syncFontFromLegado();
    // 启动时反向同步字体后，把结果记进配置文件（用户没自己选字体时才会采纳）。
    await ConfigStore.instance?.persist(by: 'legado');
  } catch (_) {
    // 字体恢复失败不影响启动。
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
  Future<void> didChangeAppLifecycleState(AppLifecycleState state) async {
    // v3.14：切到后台 / 离开时把当前设置写进统一配置文件，下次重装或升级自动恢复。
    if (state == AppLifecycleState.paused || state == AppLifecycleState.detached) {
      try {
        await ConfigStore.instance?.persist();
      } catch (_) {}
    }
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
