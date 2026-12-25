/// 纯 Dart 本地引擎自测（不依赖 Flutter、不联网）。
/// 运行：dart run tool/engine_selftest.dart
import 'dart:io';

import 'package:daily_books/core/engine.dart';
import 'package:daily_books/core/store.dart';

Map<String, dynamic> _hot(String title, {String author = '某作者'}) => <String, dynamic>{
      'title': title, 'author': author, 'language': 'chinese', 'rating': 5.0,
    };

Map<String, dynamic> _douban(String title, double rating, int votes) => <String, dynamic>{
      'title': title, 'rating': rating, 'votes': votes, 'abstract': '$title / 2024 / 出版社',
      'tags': <String>[], 'sections': <String>[], 'streak': 1, 'url': '',
    };

Map<String, dynamic> _bundle() => <String, dynamic>{
      'format': 'daily-books-bundle-v1',
      'settings': <String, dynamic>{
        'book_count': 10, 'explore_ratio': 0.0, 'auto_refill': true,
        'format_priority': <String>['epub', 'pdf'], 'format_disabled': <String>['mobi'],
      },
      'catalog': <Map<String, dynamic>>[
        <String, dynamic>{'id': 1, 'title': '剑来', 'author': '烽火戏诸侯', 'category': '男频网文', 'extension': 'epub', 'rating': 4.8, 'origin': 'library'},
        <String, dynamic>{'id': 2, 'title': '诡秘之主', 'author': '爱潜水的乌贼', 'category': '男频网文', 'extension': 'epub', 'rating': 4.9, 'origin': 'library'},
        <String, dynamic>{'id': 3, 'title': '三体', 'author': '刘慈欣', 'category': '科幻', 'extension': 'pdf', 'rating': 4.9, 'origin': 'library'},
        <String, dynamic>{'id': 4, 'title': '盗墓笔记', 'author': '南派三叔', 'category': '悬疑盗墓推理', 'extension': 'epub', 'rating': 4.6, 'origin': 'downloads'},
        <String, dynamic>{'id': 5, 'title': '某加料版', 'author': '', 'category': '成人向加料', 'extension': 'txt', 'rating': 4.0, 'origin': 'library'},
      ],
      'snapshot': <String, dynamic>{
        'zrecommend': <Map<String, dynamic>>[
          <String, dynamic>{'title': '白夜行', 'author': '东野圭吾'},
          <String, dynamic>{'title': '万历十五年', 'author': '黄仁宇'},
          <String, dynamic>{'title': '百年孤独', 'author': '加西亚·马尔克斯'},
          <String, dynamic>{'title': '被讨厌的勇气', 'author': '岸见一郎'},
        ],
        'zlib_hot_queries': <String, dynamic>{
          '玄幻': <Map<String, dynamic>>[_hot('斗破苍穹', author: '天蚕土豆'), _hot('完美世界', author: '辰东'), _hot('大奉打更人', author: '卖报小郎君'), _hot('道诡异仙', author: '狐尾的笔'), _hot('雪中悍刀行', author: '烽火戏诸侯')],
          '悬疑': <Map<String, dynamic>>[_hot('恶意', author: '东野圭吾'), _hot('罗杰疑案', author: '阿加莎'), _hot('嫌疑人X的献身', author: '东野圭吾'), _hot('沙海', author: '南派三叔')],
          '历史': <Map<String, dynamic>>[_hot('人类简史', author: '尤瓦尔·赫拉利'), _hot('全球通史', author: '斯塔夫里阿诺斯')],
          '科幻': <Map<String, dynamic>>[_hot('沙丘', author: '弗兰克·赫伯特'), _hot('星际穿越', author: '某')],
        },
      },
      'douban_pool': <Map<String, dynamic>>[
        _douban('活着', 9.4, 80000), _douban('围城', 9.0, 50000), _douban('平凡的世界', 9.0, 60000),
        _douban('小王子', 9.0, 70000), _douban('红楼梦', 9.6, 90000),
      ],
      'feedback': <Map<String, dynamic>>[],
      'tag_taste': <Map<String, dynamic>>[],
      'search_cache': <Map<String, dynamic>>[],
      'booklists': <Map<String, dynamic>>[],
    };

void _check(bool cond, String message) {
  if (!cond) {
    stderr.writeln('FAIL: $message');
    exit(1);
  }
  print('ok - $message');
}

void main() {
  final Directory tmp = Directory.systemTemp.createTempSync('daily_books_engine_test_');
  final File file = File('${tmp.path}/state.json');
  final LocalEngine engine = LocalEngine(FileStateStore(file));
  final Map<String, dynamic> summary = engine.importBundle(_bundle());
  _check(summary['catalog'] == 5, 'imports catalog');
  _check((summary['douban_pool'] as int) == 5, 'imports douban pool');

  final Map<String, dynamic> data = engine.generate(8);
  final List<Map<String, dynamic>> books = (data['books'] as List<dynamic>).cast<Map<String, dynamic>>();
  _check(books.length >= 6, 'generates a useful number of books (${books.length})');
  _check(books.every((Map<String, dynamic> b) => (b['why'] as String).isNotEmpty), 'every book has a why');
  _check(books.every((Map<String, dynamic> b) => (b['tags'] as List<dynamic>).length >= 5), 'every book has >=5 tags');
  _check(books.every((Map<String, dynamic> b) => b['family'] != 'other'), 'no unknown family');
  _check(!books.any((Map<String, dynamic> b) => '剑来' == b['title'] || '诡秘之主' == b['title']), 'owned library books are excluded');
  _check(!books.any((Map<String, dynamic> b) => (b['title'] as String).contains('加料')), 'hidden adult category excluded');
  _check(books.every((Map<String, dynamic> b) => (b['zlib_url'] as String).startsWith('https://z-lib.by/s/')), 'zlib urls are built');

  // 缓存命中：todayBooklist 不重新生成
  final Map<String, dynamic> today = engine.todayBooklist(8);
  _check(today['count'] as int >= 6, 'todayBooklist returns cached list');

  // 不感兴趣 → 更新口味 + 自动补位
  final String victim = books.first['title'] as String;
  final Map<String, dynamic> fb = engine.setFeedback(victim, 'dislike');
  _check(fb['tags_updated'] as int >= 5, 'dislike updates multiple tag tastes');
  _check(fb['auto_refill'] == true, 'auto_refill default true');
  final Map<String, dynamic> after = fb['booklist'] as Map<String, dynamic>;
  final List<dynamic> afterBooks = after['books'] as List<dynamic>;
  _check(!afterBooks.any((dynamic b) => b['title'] == victim), 'disliked book removed');
  _check(afterBooks.length == books.length, 'disliked book auto refilled (${afterBooks.length})');
  _check(engine.feedback.any((Map<String, dynamic> f) => f['title'] == victim && f['verdict'] == 'dislike'), 'feedback recorded');

  // 关掉自动补位：只剔除不补
  engine.updateSettings(<String, dynamic>{'auto_refill': false});
  final Map<String, dynamic> cur = engine.todayBooklist(8);
  final List<dynamic> curBooks = cur['books'] as List<dynamic>;
  final String victim2 = curBooks.first['title'] as String;
  final Map<String, dynamic> fb2 = engine.setFeedback(victim2, 'dislike');
  _check(fb2['auto_refill'] == false, 'auto_refill false respected');
  _check((fb2['booklist'] as Map<String, dynamic>)['count'] == curBooks.length - 1, 'no refill when disabled');

  // 喜欢：保留在换一批里，并提高相关标签口味
  final List<dynamic> now = (engine.todayBooklist(8)['books'] as List<dynamic>);
  final String likedTitle = now.firstWhere((dynamic b) => b['title'] != victim && b['title'] != victim2)['title'] as String;
  engine.setFeedback(likedTitle, 'like');
  final double betaBefore = (engine.biasInfo['tag_bias'] as Map<String, dynamic>).values.whereType<num>().fold(0.0, (double a, num b) => a + b.toDouble());
  _check(betaBefore > 0, 'tag bias has values');
  final Map<String, dynamic> re = engine.reshuffle(8);
  final List<dynamic> reBooks = re['books'] as List<dynamic>;
  _check(reBooks.any((dynamic b) => b['title'] == likedTitle), 'liked book kept after reshuffle');

  // 目录：标签隐藏敏感分类、格式筛选、搜索
  final List<dynamic> tags = engine.catalogTags();
  _check(!tags.any((dynamic t) => t['tag'] == '成人向加料'), 'hidden category absent from tags');
  _check(tags.last['tag'] == '全部', '全部 tag appended last');
  final List<dynamic> formats = engine.catalogFormats();
  _check(!formats.any((dynamic f) => f['ext'] == 'mobi'), 'disabled format not listed');
  _check(engine.catalog(format: 'epub')['total'] == 3, 'format filter works');
  _check(engine.catalog(tag: '成人向加料')['total'] == 0, 'hidden category cannot be browsed directly');
  _check(engine.catalog(q: '诡秘')['total'] == 1, 'text search works');
  _check(engine.catalog(format: 'PDF')['total'] == 1, 'format filter case-insensitive');

  // 持久化：重新打开文件，状态还在
  final LocalEngine reopened = LocalEngine(FileStateStore(file));
  _check(reopened.catalogTotal == 5, 'state persisted to disk');
  _check(reopened.feedback.length == 3, 'feedback persisted');
  _check(reopened.booklistCount >= 1, 'booklists persisted');

  // 极端情况不崩
  final LocalEngine empty = LocalEngine(MemoryStateStore());
  final Map<String, dynamic> emptyGen = empty.generate(5);
  _check(emptyGen['count'] == 0, 'empty state generates empty list without crashing');
  _check(empty.catalogTags().length == 1, 'empty catalog has only 全部 tag');

  tmp.deleteSync(recursive: true);
  print('\nALL DART ENGINE TESTS PASSED');
}
