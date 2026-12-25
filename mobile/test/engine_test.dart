import 'dart:io';

import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';
import 'package:test/test.dart';

Map<String, dynamic> _hot(String title) => <String, dynamic>{
      'title': title, 'author': '某作者', 'language': 'chinese', 'rating': 5.0,
    };

Map<String, dynamic> _bundle() => <String, dynamic>{
      'format': 'daily-books-bundle-v1',
      'settings': <String, dynamic>{
        'book_count': 8, 'explore_ratio': 0.0, 'auto_refill': true,
        'format_priority': <String>['epub', 'pdf'], 'format_disabled': <String>['mobi'],
      },
      'catalog': <Map<String, dynamic>>[
        <String, dynamic>{'id': 1, 'title': '剑来', 'author': '烽火戏诸侯', 'category': '男频网文', 'extension': 'epub', 'rating': 4.8, 'origin': 'library'},
        <String, dynamic>{'id': 2, 'title': '三体', 'author': '刘慈欣', 'category': '科幻', 'extension': 'pdf', 'rating': 4.9, 'origin': 'library'},
        <String, dynamic>{'id': 3, 'title': '某加料版', 'author': '', 'category': '成人向加料', 'extension': 'txt', 'rating': 4.0, 'origin': 'library'},
      ],
      'snapshot': <String, dynamic>{
        'zrecommend': <Map<String, dynamic>>[
          <String, dynamic>{'title': '白夜行', 'author': '东野圭吾'},
          <String, dynamic>{'title': '万历十五年', 'author': '黄仁宇'},
          <String, dynamic>{'title': '百年孤独', 'author': '加西亚·马尔克斯'},
        ],
        'zlib_hot_queries': <String, dynamic>{
          '玄幻': <Map<String, dynamic>>[_hot('斗破苍穹'), _hot('完美世界'), _hot('大奉打更人'), _hot('道诡异仙'), _hot('雪中悍刀行')],
          '悬疑': <Map<String, dynamic>>[_hot('恶意'), _hot('罗杰疑案'), _hot('沙海')],
          '历史': <Map<String, dynamic>>[_hot('人类简史')],
          '科幻': <Map<String, dynamic>>[_hot('沙丘')],
        },
      },
      'douban_pool': <Map<String, dynamic>>[
        <String, dynamic>{'title': '活着', 'rating': 9.4, 'votes': 80000, 'abstract': '活着 / 2024', 'tags': <String>[], 'sections': <String>[], 'streak': 1},
        <String, dynamic>{'title': '围城', 'rating': 9.0, 'votes': 50000, 'abstract': '围城 / 2024', 'tags': <String>[], 'sections': <String>[], 'streak': 1},
      ],
      'feedback': <Map<String, dynamic>>[],
      'tag_taste': <Map<String, dynamic>>[],
      'search_cache': <Map<String, dynamic>>[],
      'booklists': <Map<String, dynamic>>[],
    };

void main() {
  test('offline recommendation flow works end to end', () {
    final Directory tmp = Directory.systemTemp.createTempSync('daily_books_test_');
    final File file = File('${tmp.path}/state.json');
    final LocalEngine engine = LocalEngine(FileStateStore(file));
    final Map<String, dynamic> summary = engine.importBundle(_bundle());
    expect(summary['catalog'], 3);

    final Map<String, dynamic> data = engine.generate(8);
    final List<Map<String, dynamic>> books =
        (data['books'] as List<dynamic>).cast<Map<String, dynamic>>();
    expect(books.length, 8);
    expect(books.every((Map<String, dynamic> b) => (b['why'] as String).isNotEmpty), isTrue);
    expect(books.every((Map<String, dynamic> b) => (b['tags'] as List<dynamic>).length >= 5), isTrue);
    expect(books.any((Map<String, dynamic> b) => b['title'] == '剑来'), isFalse);
    expect(books.any((Map<String, dynamic> b) => (b['title'] as String).contains('加料')), isFalse);
    expect(books.every((Map<String, dynamic> b) => (b['zlib_url'] as String).startsWith('https://z-lib.by/s/')), isTrue);

    // 不感兴趣：口味更新 + 自动补位
    final String victim = books.first['title'] as String;
    final Map<String, dynamic> fb = engine.setFeedback(victim, 'dislike');
    expect(fb['tags_updated'], greaterThanOrEqualTo(5));
    final Map<String, dynamic> after = fb['booklist'] as Map<String, dynamic>;
    expect((after['books'] as List<dynamic>).any((dynamic b) => b['title'] == victim), isFalse);
    expect(after['count'], books.length);

    // 关掉补位：只剔除
    engine.updateSettings(<String, dynamic>{'auto_refill': false});
    final List<dynamic> now = engine.todayBooklist(8)['books'] as List<dynamic>;
    final String victim2 = now.first['title'] as String;
    final Map<String, dynamic> fb2 = engine.setFeedback(victim2, 'dislike');
    expect((fb2['booklist'] as Map<String, dynamic>)['count'], now.length - 1);

    // 目录
    final List<dynamic> tags = engine.catalogTags();
    expect(tags.any((dynamic t) => t['tag'] == '成人向加料'), isFalse);
    expect(tags.last['tag'], '全部');
    expect(engine.catalog(format: 'epub')['total'], 1);
    expect(engine.catalog(q: '三体')['total'], 1);
    expect(engine.catalog(tag: '成人向加料')['total'], 0);

    // 持久化：重新打开文件仍在
    final LocalEngine reopened = LocalEngine(FileStateStore(file));
    expect(reopened.catalogTotal, 3);
    expect(reopened.feedback.length, 2);
    tmp.deleteSync(recursive: true);
  });
}
