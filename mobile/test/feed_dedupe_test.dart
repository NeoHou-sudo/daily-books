import 'package:flutter_test/flutter_test.dart';
import 'package:daily_books/screens/feed_screen.dart';
import 'package:daily_books/widgets/feed_card.dart';

void main() {
  test('追加去重：同一次浏览内不出现重复书名', () {
    final List<FeedItem> existing = <FeedItem>[
      const FeedItem(title: '绝叫'),
      const FeedItem(title: '1367'),
    ];
    final List<FeedItem> incoming = <FeedItem>[
      const FeedItem(title: '绝叫'), // 已经出现过
      const FeedItem(title: '翦商'),
      const FeedItem(title: '翦商'), // 本批内重复
      const FeedItem(title: '存在主义心理治疗'),
    ];
    final List<FeedItem> fresh = appendUniqueFeedItems(existing, incoming);
    expect(fresh.map((FeedItem c) => c.title).toList(), <String>['翦商', '存在主义心理治疗']);
  });

  test('全是重复时返回空', () {
    final List<FeedItem> existing = <FeedItem>[const FeedItem(title: '绝叫')];
    expect(appendUniqueFeedItems(existing, <FeedItem>[const FeedItem(title: '绝叫')]), isEmpty);
  });
}
