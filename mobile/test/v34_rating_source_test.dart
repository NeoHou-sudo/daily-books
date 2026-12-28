import 'package:daily_books/rust/native_bridge.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:daily_books/widgets/feed_card.dart';
import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

/// 假引擎：推荐流只给一本书，卡片字段按构造参数返回。
class _FakeBridge extends NativeBridge {
  _FakeBridge(this.book) {
    available = true;
  }

  final Map<String, dynamic> book;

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
          'books': <Object?>[book],
          'has_more': false,
        };
      default:
        return <String, dynamic>{'ok': false, 'error': '未实现 $method'};
    }
  }
}

void main() {
  testWidgets('卡片评分优先 douban_rating，徽标带「豆瓣」小字',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(<String, dynamic>{
      'title': '三体',
      'author': '刘慈欣',
      'douban_rating': 8.9,
      'rating': 4.0,
    });
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('8.9'), findsOneWidget);
    expect(find.text('豆瓣'), findsOneWidget);
    // 不是 zlib 那个 5 分制。
    expect(find.textContaining('zlib'), findsNothing);
  });

  testWidgets('没有豆瓣评分时退回 zlib 5 分制（原样显示 4.2）并标「zlib」',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(<String, dynamic>{
      'title': '翦商',
      'author': '李硕',
      'rating': 4.2,
    });
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('4.2'), findsOneWidget);
    expect(find.text('8.4'), findsNothing);
    expect(find.text('zlib'), findsOneWidget);
    expect(find.text('豆瓣'), findsNothing);
  });

  testWidgets('v3.10：书库栏 5.0 分显示成「5.0 zlib」，不再 ×2 成「10.0 zlib」',
      (WidgetTester tester) async {
    final _FakeBridge bridge = _FakeBridge(<String, dynamic>{
      'title': '我在无限游戏里封神',
      'author': '壶鱼辣椒',
      'rating': 5.0,
      'rating_scale': 5.0,
      'source': 'catalog',
    });
    await tester.pumpWidget(MaterialApp(home: FeedScreen(bridge: bridge)));
    await tester.pumpAndSettle();

    expect(find.text('5.0'), findsOneWidget);
    expect(find.text('10.0'), findsNothing);
    expect(find.text('zlib'), findsOneWidget);
  });

  test('ratingDisplayOf：豆瓣优先；各按自己的分制原样显示（不再 ×2）', () {
    final RatingDisplay douban = ratingDisplayOf(<String, dynamic>{
      'douban_rating': 8.9,
      'rating': 4.0,
    });
    expect(douban.value, 8.9);
    expect(douban.source, RatingSource.douban);
    expect(douban.label, '8.9');

    final RatingDisplay nested = ratingDisplayOf(<String, dynamic>{
      'douban': <String, dynamic>{'rating': 7.5},
      'composite': 3.8,
    });
    expect(nested.value, 7.5);
    expect(nested.source, RatingSource.douban);

    final RatingDisplay zlib = ratingDisplayOf(<String, dynamic>{
      'composite': 4.5,
    });
    expect(zlib.value, 4.5);
    expect(zlib.source, RatingSource.zlib);

    // 书库栏 / 下载记录栏：5 分制 5.0 原样显示，不 ×2。
    final RatingDisplay catalog = ratingDisplayOf(<String, dynamic>{
      'rating': 5.0,
      'rating_scale': 5.0,
    });
    expect(catalog.value, 5.0);
    expect(catalog.source, RatingSource.zlib);
    expect(catalog.label, '5.0');

    // 明确标 10 分制的（豆瓣来源的卡片）原样显示、标「豆瓣」。
    final RatingDisplay ten = ratingDisplayOf(<String, dynamic>{
      'rating': 9.3,
      'rating_scale': 10.0,
    });
    expect(ten.value, 9.3);
    expect(ten.source, RatingSource.douban);

    final RatingDisplay none = ratingDisplayOf(<String, dynamic>{'title': 'x'});
    expect(none.isEmpty, isTrue);
    expect(none.label, '');
    expect(ratingSourceLabel(RatingSource.none), '');
  });

  test('feedItemFromJson：带豆瓣评分与来源一起落到 FeedItem', () {
    const FeedItem item = FeedItem(
      title: '三体',
      rating: 8.9,
      ratingSource: RatingSource.douban,
    );
    expect(item.rating, 8.9);
    expect(item.ratingSource, RatingSource.douban);

    final FeedItem fromJson = feedItemFromJson(<String, dynamic>{
      'title': '三体',
      'author': '刘慈欣',
      'douban_rating': 8.9,
      'rating': 4.0,
    });
    expect(fromJson.rating, 8.9);
    expect(fromJson.ratingSource, RatingSource.douban);
  });
}