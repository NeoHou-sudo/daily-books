import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/book_detail_screen.dart';
import 'package:daily_books/screens/bookshelf_screen.dart';
import 'package:daily_books/widgets/book_rating.dart';
import 'package:daily_books/widgets/cover_image.dart';
import 'package:daily_books/widgets/feed_card.dart' show FeedItem, RatingSource;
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

/// 把测试画布设成手机尺寸（360×800dp）：默认 800×600 的横屏画布会让仿真书架
/// 每格封面过大而溢出，测的不是真机上的样子。
void _usePhoneSurface(WidgetTester tester) {
  tester.view.physicalSize = const Size(360 * 3, 800 * 3);
  tester.view.devicePixelRatio = 3;
  addTearDown(tester.view.resetPhysicalSize);
  addTearDown(tester.view.resetDevicePixelRatio);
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

  testWidgets('仿真书架：封面右下角显示评分角标（0 星也要看得见）',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
      _entry(id: 1, userRating: 0.0, ratingSet: true),
      _entry(id: 2, title: '《茶馆》', userRating: 0.0, ratingSet: false),
    ]);
    await tester.pumpWidget(MaterialApp(home: BookshelfScreen(bridge: bridge)));
    await tester.pump();
    await tester.pump(const Duration(seconds: 1));

    // 打过 0 星的书：角标显示「0」，且落在封面范围内；没评分的书不显示角标。
    final Finder badge = find.text('0');
    expect(badge, findsOneWidget);
    final Rect coverRect = tester.getRect(find.byType(CoverImage).first);
    final Rect badgeRect = tester.getRect(badge);
    expect(coverRect.contains(badgeRect.center), isTrue);
  });

  testWidgets('详情页：没入架的书不打分，改为提示「加入书架后才能评分」',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final FakeShelfBridge bridge = FakeShelfBridge(items: <Map<String, dynamic>>[
      _entry(id: 3, title: '别的书', ratingSet: true, userRating: 2.0),
    ]);
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(title: '《茶馆》', author: '老舍'),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();
    await tester.dragUntilVisible(
      find.textContaining('加入书架后才能评分'),
      find.byType(ListView),
      const Offset(0, -200),
    );
    await tester.pumpAndSettle();

    // 不显示可点的星级（避免点了报「书架里没有 id=0 的书」），只给一句提示。
    expect(find.byType(BookRating), findsNothing);
    expect(find.textContaining('加入书架后才能评分'), findsOneWidget);
    expect(bridge.rateParams, isEmpty);
  });

  testWidgets('详情页：豆瓣来源的 9.0 不会被误标成「zlib 9.0」',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final FakeShelfBridge bridge = FakeShelfBridge();
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(
          title: '早安，怪物',
          author: '凯瑟琳·吉尔迪纳',
          rating: 9.0,
          ratingSource: RatingSource.douban,
          raw: <String, dynamic>{'rating': 9.0, 'rating_scale': 10.0, 'source': 'douban'},
        ),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.textContaining('zlib '), findsNothing);
    expect(find.textContaining('豆瓣 9.0'), findsWidgets);
  });

  testWidgets('详情页：Z-Library 5 分制的 4.6 显示成「zlib 4.6」',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
    final FakeShelfBridge bridge = FakeShelfBridge();
    await tester.pumpWidget(MaterialApp(
      home: BookDetailScreen(
        item: const FeedItem(
          title: '我在无限游戏里封神',
          author: '壶鱼辣椒',
          rating: 5.0,
          ratingSource: RatingSource.zlib,
          raw: <String, dynamic>{'rating': 4.6, 'rating_scale': 5.0, 'source': 'zsearch'},
        ),
        bridge: bridge,
      ),
    ));
    await tester.pumpAndSettle();

    expect(find.textContaining('zlib 4.6'), findsWidgets);
    expect(find.textContaining('豆瓣 '), findsNothing);
  });

  testWidgets('长按菜单有「改评分」，点开评分对话框能打到 0 星',
      (WidgetTester tester) async {
    _usePhoneSurface(tester);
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
