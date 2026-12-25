import 'dart:io';

import 'package:flutter/material.dart';
import 'package:path_provider/path_provider.dart';

import 'core/engine.dart';
import 'core/store.dart';
import 'local/local_client.dart';
import 'screens/home_shell.dart';
import 'theme/app_theme.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();

  // 完全本地运行：数据存在 App 私有目录，不需要后端、不需要网络。
  final Directory dir = await getApplicationSupportDirectory();
  final File stateFile = File('${dir.path}/daily_books_state.json');
  final LocalEngine engine = LocalEngine(FileStateStore(stateFile));
  final LocalClient client = LocalClient(engine);

  runApp(DailyBooksApp(client: client));
}

class DailyBooksApp extends StatelessWidget {
  const DailyBooksApp({super.key, required this.client});

  final LocalClient client;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      title: '每日书单',
      debugShowCheckedModeBanner: false,
      theme: buildAppTheme(),
      home: HomeShell(client: client),
    );
  }
}
