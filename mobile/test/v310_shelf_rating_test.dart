import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/bookshelf_screen.dart';
import 'package:daily_books/widgets/book_rating.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// v3.10 AC8：书架里的「我给的评分」与在书架里改评分（含 0 星与清除）。
///
/// 引擎用假桥：`bookshelf.list` 回真实条目形状（含 `user_rating` / `rating_set`），
/// `books.rate` 回成功。评分写库的逻辑在 `book_rating_test.dart` 与 Rust 侧已验过，
/// 这里验「书架卡片显示 + 从书架能改」。
///
/// 两种书架视图（列表 / 仿真书架）都不依赖 SharedPreferences：
/// `AppPrefsScope.maybeOf` 没挂载时返回 `null` → `shelfView != 'list'` → 仿真书架。
/// 评分在两处都能改：列表卡片有一行评分，仿真书架封面上有评分角标，长按菜单都有「改评分」。

class FakeShelfBridge extends NativeBridge {
  FakeShelfBridge({this.items = const <Map<String, dynamic>>[]}) {
    available = true;
  }

  final List<Map<String, dynamic>> items;
  final List<Map<String, dynamic>> rateParams = <Map<String, dynamic>>[];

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
      case 'books.rate':
        rateParams.add(params);
        return <String, dynamic>{
          'ok': true,
          'item': <String, dynamic>{
            'id': params['book_id'],
            'user_rating': params['rating'] ?? 0,
            'rating_set': !params['clear'],
          },
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '方法不存在'};
    }
  }
}

Map<String, dynamic> _entry({
  int id = 1,
  String title = '《地煞七十二变》',
  double userRating = 0.0,
  bool ratingSet = false,
}) {
  return <String, dynamic>{
    'id': id,
    'title': title,
    'author': '合阳祭酒',
    'format': 'epub',
    'status': 'want',
    'group_name': '默认',
    'starred': false,
    'progress': 0.2,
    'total_chapters': 10,
    'category': '玄幻',
    'user_rating': userRating,
    'rating_set': ratingSet,
  };
}

void main() {
  test('bookRatingLabel：未评分与「我给了 0 星」是两种不同的文案', () {
    expect(bookRatingLabel(false, 0.0), '未评分');
    expect(bookRatingLabel(true, 0.0), '我给了 0 星');
    expect(bookRatingLabel(true, 3.0), '我给了 3 星');
    // 0 星与未评分必须能区分开（AC5 / AC8 的核心判据）。
    expect(
      bookRatingLabel(true, 0.0),
      isNot(bookRatingLabel(false, 0.0)),
    );
  });

  test('ratingPreloadOf：读不出评分字段时按未评分处理', () {
    final RatingPreload none = ratingPreloadOf(_entry());
    expect(none.bookId, 1);
    expect(none.ratingSet, isFalse);
    expect(none.userRating, 0.0);

    final RatingPreload rated =
        ratingPreloadOf(_entry(id: 7, userRating: 5.0, ratingSet: true));
    expect(rated.ratingSet, isTrue);
    expect(rated.userRating, 5.0);
  });

  testWidgets('长按菜单有「改评分」，点开评分对话框能打到 0 星',
      (WidgetTester tester) async {
    final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
      _entry(id: 1, userRating: 4.0, ratingSet: true),
    ]);
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    expect(find.text('《地煞七十二变》'), findsWidgets);

    // 长按封面 → 底部菜单。
    await tester.longPress(
      find.text('《地煞七十二变》').first,
      warnIfMissed: false,
    );
    await tester.pumpAndSettle();

    final Finder rateTile = find.textContaining('改评分');
    expect(rateTile, findsWidgets,
        reason: '长按菜单应出现「改评分」');
    await tester.tap(rateTile.first, warnIfMissed: false);
    await tester.pumpAndSettle();

    expect(find.byType(BookRating), findsOneWidget);
    await tester.tap(find.byKey(const ValueKey<String>('rating-打 0 分')));
    await tester.pumpAndSettle();
    expect(bridge.rateParams, isNotEmpty);
    expect(bridge.rateParams.last['rating'], 0.0);
    expect(bridge.rateParams.last['book_id'], 1);

    // 关闭对话框。
    await tester.tapAt(const Offset(10, 10));
    await tester.pumpAndSettle();
    expect(find.byType(BookRating), findsNothing);
  });
}
