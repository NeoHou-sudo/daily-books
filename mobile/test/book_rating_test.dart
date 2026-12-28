import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/widgets/book_rating.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：`books.rate` / `bookshelf.list` 按脚本返回，并记下收到的参数。
class _FakeBridge extends NativeBridge {
  _FakeBridge({this.rateResult = const <String, dynamic>{'ok': true}}) {
    available = true;
  }

  final Map<String, dynamic> rateResult;
  final List<Map<String, dynamic>> entries = <Map<String, dynamic>>[];
  final List<MapEntry<String, Map<String, dynamic>>> calls = <MapEntry<String, Map<String, dynamic>>>[];
  final List<Map<String, dynamic>> rateParams = <Map<String, dynamic>>[];

  @override
  Future<Map<String, dynamic>> call(
    String method, [
    Map<String, dynamic> params = const <String, dynamic>{},
  ]) async {
    calls.add(MapEntry<String, Map<String, dynamic>>(method, params));
    switch (method) {
      case 'bookshelf.list':
        return <String, dynamic>{
          'ok': true,
          'items': <Object?>[],
        };
      case 'books.rate':
        rateParams.add(params);
        return rateResult;
      default:
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
    }
  }
}

Future<void> _pumpRating(
  WidgetTester tester, {
  required _FakeBridge bridge,
  bool ratingSet = false,
  double userRating = 0.0,
  int bookId = 7,
}) async {
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: BookRating(
          bookId: bookId,
          ratingSet: ratingSet,
          userRating: userRating,
          bridge: bridge,
        ),
      ),
    ),
  );
}

Finder _star(int index) => find.byKey(ValueKey<String>('rating-star-$index'));
Finder _chip(String label) => find.byKey(ValueKey<String>('rating-$label'));

void main() {
  testWidgets('未评分：显示「未评分」且没有实心星', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _pumpRating(tester, bridge: bridge);

    expect(find.text('未评分'), findsOneWidget);
    expect(find.text('我给了'), findsNothing);
    expect(find.byIcon(Icons.star_rounded), findsNothing);
    expect(find.byIcon(Icons.star_border_rounded), findsNWidgets(5));
    // 未评分时不出现「打 0 分」与「清除」。
    expect(_chip('打 0 分'), findsNothing);
    expect(_chip('清除'), findsNothing);
  });

  testWidgets('点第 3 颗星：books.rate 带 rating 3.0，显示「我给了 3 星」',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _pumpRating(tester, bridge: bridge);

    await tester.tap(_star(3));
    await tester.pump();

    expect(bridge.rateParams, hasLength(1));
    expect(bridge.rateParams.single['book_id'], 7);
    expect(bridge.rateParams.single['rating'], 3.0);
    expect(bridge.rateParams.single['clear'], isNot(true));
    expect(find.text('我给了 3 星'), findsOneWidget);
    expect(find.byIcon(Icons.star_rounded), findsNWidgets(3));
    expect(find.byIcon(Icons.star_border_rounded), findsNWidgets(2));
  });

  testWidgets('已评分的书：点「打 0 分」发 rating 0.0，显示「我给了 0 星」',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _pumpRating(tester, bridge: bridge, ratingSet: true, userRating: 4.0);

    expect(find.text('我给了 4 星'), findsOneWidget);
    await tester.tap(_chip('打 0 分'));
    await tester.pump();

    expect(bridge.rateParams.single['rating'], 0.0);
    expect(find.text('我给了 0 星'), findsOneWidget);
    expect(find.byIcon(Icons.star_rounded), findsNothing);
  });

  testWidgets('点「清除」发 clear: true，回到「未评分」', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _pumpRating(tester, bridge: bridge, ratingSet: true, userRating: 2.0);

    await tester.tap(_chip('清除'));
    await tester.pump();

    expect(bridge.rateParams.single['clear'], true);
    expect(bridge.rateParams.single['rating'], isNull);
    expect(find.text('未评分'), findsOneWidget);
    expect(find.byIcon(Icons.star_rounded), findsNothing);
  });

  testWidgets('引擎报错：界面回滚且原样弹出中文错误', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(
      rateResult: const <String, dynamic>{'ok': false, 'error': '评分超出范围'},
    );
    await _pumpRating(tester, bridge: bridge);

    await tester.tap(_star(5));
    await tester.pump();

    expect(find.text('未评分'), findsOneWidget);
    expect(find.text('我给了 5 星'), findsNothing);
    expect(find.byIcon(Icons.star_rounded), findsNothing);
    await tester.pumpAndSettle();
    expect(find.text('评分超出范围'), findsOneWidget);
  });

  testWidgets('假桥：未入架的书也能评分（bridge 参数）', (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge();
    await _pumpRating(tester, bridge: bridge, bookId: 42);

    await tester.tap(_star(1));
    await tester.pump();
    expect(bridge.rateParams.single['book_id'], 42);
    expect(find.text('我给了 1 星'), findsOneWidget);
  });

  test('bookRatingLabel 三态', () {
    expect(bookRatingLabel(false, 0.0), '未评分');
    expect(bookRatingLabel(true, 0.0), '我给了 0 星');
    expect(bookRatingLabel(true, 3.0), '我给了 3 星');
    expect(bookRatingLabel(true, 5.0), '我给了 5 星');
  });

  test('ratingPreloadOf 读书架条目', () {
    const RatingPreload none = RatingPreload();
    expect(none.bookId, 0);
    expect(none.ratingSet, isFalse);
    expect(none.userRating, 0.0);

    final RatingPreload rated = ratingPreloadOf(<String, dynamic>{
      'id': 9,
      'user_rating': 2.0,
      'rating_set': true,
    });
    expect(rated.bookId, 9);
    expect(rated.ratingSet, isTrue);
    expect(rated.userRating, 2.0);

    // 有评分字段但 rating_set 为 false：仍是「未评分」。
    final RatingPreload unset = ratingPreloadOf(<String, dynamic>{'id': 1});
    expect(unset.ratingSet, isFalse);
  });

  testWidgets('手机宽度（360dp）的评分对话框里「清除」在卡片内、点得到',
      (WidgetTester tester) async {
    tester.view.physicalSize = const Size(360 * 3, 640 * 3);
    tester.view.devicePixelRatio = 3;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final _FakeBridge bridge = _FakeBridge();
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: AlertDialog(
            title: const Text('1984'),
            content: BookRating(
              bookId: 7,
              ratingSet: true,
              userRating: 3.0,
              bridge: bridge,
              starSize: 24,
            ),
          ),
        ),
      ),
    );
    await tester.pump();

    // 没有溢出报错。
    expect(tester.takeException(), isNull);

    // 「清除」按钮必须整个落在对话框卡片范围内。
    final Rect dialog = tester.getRect(find.byType(AlertDialog));
    final Rect chip = tester.getRect(_chip('清除'));
    expect(
      chip.left >= dialog.left &&
          chip.right <= dialog.right &&
          chip.top >= dialog.top &&
          chip.bottom <= dialog.bottom,
      isTrue,
      reason: '「清除」按钮 $chip 应在对话框 $dialog 内',
    );

    await tester.tap(_chip('清除'));
    await tester.pump();
    expect(bridge.rateParams.single['clear'], true);
    expect(find.text('未评分'), findsOneWidget);
  });
}