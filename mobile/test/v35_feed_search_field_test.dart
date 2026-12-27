import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：推荐流为空（走空态，但顶部搜索框照常显示），便于量搜索框样式。
class _FakeBridge extends NativeBridge {
  _FakeBridge() {
    available = true;
  }

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{'ok': true, 'items': <Object?>[]};
      case 'zlib.status':
        return <String, dynamic>{'ok': true, 'configured': false, 'quota': null};
      case 'zlib.sync_status':
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
      case 'feed.reset':
        return <String, dynamic>{'ok': true};
      case 'feed.start':
        return <String, dynamic>{
          'ok': true,
          'session_id': 's1',
          'phase': 'online',
          'books': <Object?>[],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  testWidgets('320dp 窄屏：提示词完整、输入与框体垂直居中、按钮不溢出',
      (WidgetTester tester) async {
    await tester.binding.setSurfaceSize(const Size(320, 568));
    try {
      await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: _FakeBridge())));
      await tester.pumpAndSettle();

      final Finder field = find.byKey(const Key('feed-search-field'));
      final Finder submit = find.byKey(const Key('feed-search-submit'));
      expect(field, findsOneWidget);
      expect(submit, findsOneWidget);
      final RenderBox fieldRender = tester.renderObject(field);

      // 提示词一行完整显示，不被截断（TextField 内部给提示 Text 固定带 ellipsis，
      // 所以判「渲染出来的宽度是否放得下」，而不是看 overflow 属性）。
      final Text hint = tester.widget<Text>(find.text('搜索书名 / 作者'));
      expect(hint.data, '搜索书名 / 作者');
      final RenderBox hintRender = tester.renderObject(find.text('搜索书名 / 作者'));
      expect(hintRender.size.width, lessThanOrEqualTo(fieldRender.size.width),
          reason: '提示词要能在一行内放下');
      // 提示与输入同一字号（14），避免「提示小、输入大」的对不齐。
      final TextField textField = tester.widget<TextField>(field);
      expect(textField.style?.fontSize, 14);
      expect(textField.decoration!.hintStyle?.fontSize, 14);

      // 输入文字垂直居中：文字到框体上下边的留白要对称。
      // 框体 = 包住输入框的那一层带圆角的容器（用户眼里的那个搜索框）。
      // 比「文字盒子中心」更准：Text 的盒子带行高，中心本身会偏高一点点。
      final RenderBox frameRender = tester.renderObject(
        find.ancestor(
          of: field,
          matching: find.byWidgetPredicate(
              (Widget w) => w is DecoratedBox && w.decoration is BoxDecoration),
        ),
      );
      final Offset frameTopLeft = frameRender.localToGlobal(Offset.zero);
      final double textTop =
          tester.getTopLeft(find.text('搜索书名 / 作者')).dy - frameTopLeft.dy;
      final double textBottom = textTop + hintRender.size.height;
      final double gapTop = textTop;
      final double gapBottom = frameRender.size.height - textBottom;
      expect(gapTop, moreOrLessEquals(gapBottom, epsilon: 2.0),
          reason: '输入文字上下留白要对称');

      // 右侧按钮 36×36，且整体不超出搜索框。
      final IconButton button = tester.widget<IconButton>(submit);
      expect(button.constraints!.minWidth, 36);
      expect(button.constraints!.minHeight, 36);
      final RenderBox buttonRender = tester.renderObject(submit);
      final double left = buttonRender.localToGlobal(Offset.zero).dx;
      final double right = left + buttonRender.size.width;
      // 按钮完全落在窗口宽度内（不溢出屏幕右边缘）。
      expect(right, lessThanOrEqualTo(320.0), reason: '搜索按钮不能溢出窗口');
      expect(left, greaterThanOrEqualTo(0.0), reason: '搜索按钮不能溢出窗口左缘');
    } finally {
      await tester.binding.setSurfaceSize(null);
    }
  });
}