import 'package:daily_books/reader/reader_settings_sheet.dart';
import 'package:daily_books/reader/reader_theme.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('设置面板（v3.4 新增项）', () {
  testWidgets('设置面板能渲染出九宫格、页眉页脚、动画时长、字重', (tester) async {
    await tester.pumpWidget(MaterialApp(
      home: Builder(builder: (BuildContext ctx) {
        return Scaffold(
          body: SizedBox(
            width: 400,
            height: 800,
            child: Align(
              alignment: Alignment.topCenter,
              child: TextButton(
                onPressed: () => showReaderSettingsSheet(
                  ctx,
                  config: ReaderConfig(),
                  palette: readerPaletteById('warm'),
                ),
                child: const Text('open'),
              ),
            ),
          ),
        );
      }),
    ));
    await tester.tap(find.text('open'));
    await tester.pumpAndSettle();
    expect(find.text('阅读设置'), findsOneWidget);
    expect(find.text('动画时长（毫秒）'), findsOneWidget);
    expect(find.text('仿真'), findsOneWidget);
    expect(find.text('字重'), findsOneWidget);
    expect(find.text('页眉'), findsOneWidget);
    expect(find.text('页脚'), findsOneWidget);
    expect(find.text('九宫格点击区域'), findsOneWidget);
    // 九宫格里能看到格子（面板高度只露出一部分，格子在滚动区内）。
    expect(find.text('菜单'), findsWidgets);
    expect(find.text('上一页'), findsWidgets);
    expect(find.text('下一页'), findsWidgets);
    await tester.pumpAndSettle();
    });
  });
}