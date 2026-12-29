import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/about_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.11 AC6：关于页的版本号与许可证。
///
/// - 版本读引擎 `app.info` 的 `version`（`NativeBridge.instance`），拿不到显示 3.13.0；
/// - 许可证改 GPL-3.0 并注明内嵌开源阅读（LegadoTeam/legado）。

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  testWidgets('版本号：引擎没给时显示兜底 3.13.0', (WidgetTester tester) async {
    await tester.pumpWidget(const MaterialApp(home: AboutPage()));
    await tester.pumpAndSettle();
    expect(find.text('每日书单 App 3.13.0'), findsOneWidget);
  });

  testWidgets('版本号：读引擎给的 version', (WidgetTester tester) async {
    final NativeBridge bridge = NativeBridge()
      ..available = true
      ..info = <String, dynamic>{'version': '3.13.0'};
    NativeBridge.instance = bridge;
    addTearDown(() => NativeBridge.instance = null);

    await tester.pumpWidget(const MaterialApp(home: AboutPage()));
    await tester.pumpAndSettle();
    expect(find.text('每日书单 App 3.13.0'), findsOneWidget);
  });

  testWidgets('许可证：GPL-3.0 并注明内嵌开源阅读（Legado）', (WidgetTester tester) async {
    await tester.pumpWidget(const MaterialApp(home: AboutPage()));
    await tester.pumpAndSettle();

    await tester.tap(find.text('开源许可'));
    await tester.pumpAndSettle();

    final Finder license = find.textContaining('本 App 采用 GPL-3.0 许可');
    expect(license, findsOneWidget);
    expect(find.textContaining('LegadoTeam/legado'), findsOneWidget);
    expect(find.textContaining('MIT 许可'), findsNothing);
  });
}
