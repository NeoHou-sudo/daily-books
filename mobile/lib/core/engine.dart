/// 纯 Dart 本地推荐引擎（离线、无服务器、毫秒级）。
///
/// 是后端 `services/recommender.py` + `services/feedback.py` + `services/taste.py`
/// 的本地移植：书库候选、多源评分加权、多维标签口味 Thompson Sampling、
/// 探索位配额、历史轮换惩罚、换一批/补位、目录检索全在手机上完成。
library;

import 'dart:math' as math;

import 'store.dart';
import 'tags.dart';
import 'taste.dart';
import 'taxonomy.dart';

// ------------------------------------------------------------------ 常量

const int countMin = 1;
const int countMax = 50;
const double doubanShare = 0.3;
const double recencyFloor = 0.6;
const double remainderBiasMin = 0.6;
const double tasteWeight = 0.8;
const double compositeBonus = 0.3;
const int poolFactor = 3;
const int searchMaxQueries = 6;
const double searchMinRating = 4.5;
const double doubanMinRating = 8.0;
const int doubanMinVotes = 200;
const int historyKeepDays = 45;
const String zlibDefaultBase = 'https://z-lib.by';

const List<String> searchLangOk = <String>['chinese', 'zh', '中文', ''];

const Map<String, List<String>> searchGenres = <String, List<String>>{
  'webnovel': <String>['无限流', '玄幻', '都市', '重生', '系统流', '高武', '仙侠', '无限游戏', '诸天', '热血', '官场'],
  'suspense': <String>['盗墓', '悬疑', '克苏鲁'],
  'psychology': <String>['心理学'],
  'history': <String>['历史'],
  'literature': <String>['文学'],
  'scifi': <String>['科幻'],
};

const Map<String, String> sourceLabel = <String, String>{
  // v3.10 AC6-a4：来源写全称（搜索卡片不再拼搜索词）。
  'zhot': 'Z-Library 热门',
  'zrec': 'Z-Library 推荐',
  'zsearch': 'Z-Library 搜索',
  'douban': '豆瓣热榜',
};

const Map<String, dynamic> defaultSettings = <String, dynamic>{
  'book_count': 10,
  'explore_ratio': 0.2,
  'format_priority': <String>['epub', 'azw3', 'mobi', 'pdf', 'fb2', 'rtf', 'docx', 'txt'],
  'format_disabled': <String>[],
  'auto_refill': true,
  'catalog_page_size': 24,
  'theme': 'warm',
};

double _d(Object? value, [double fallback = 0]) {
  if (value is num) return value.toDouble();
  if (value is String) return double.tryParse(value) ?? fallback;
  return fallback;
}

int _i(Object? value, [int fallback = 0]) {
  if (value is int) return value;
  if (value is num) return value.toInt();
  if (value is String) return int.tryParse(value) ?? fallback;
  return fallback;
}

String _s(Object? value, [String fallback = '']) => value?.toString() ?? fallback;

Map<String, dynamic> _map(Object? value) {
  if (value is Map<String, dynamic>) return value;
  if (value is Map) return value.map((Object? k, Object? v) => MapEntry<String, dynamic>(k.toString(), v));
  return <String, dynamic>{};
}

List<Map<String, dynamic>> _maps(Object? value) {
  if (value is! List) return <Map<String, dynamic>>[];
  return value.whereType<Map>().map(_map).toList();
}

String _today() {
  final DateTime now = DateTime.now();
  return '${now.year.toString().padLeft(4, '0')}-${now.month.toString().padLeft(2, '0')}-${now.day.toString().padLeft(2, '0')}';
}

int _dayOrdinal(String day) {
  try {
    return DateTime.parse(day).millisecondsSinceEpoch ~/ 86400000;
  } catch (_) {
    return 0;
  }
}

String _urlWith(String title, String base) {
  return '$base/s/${Uri.encodeComponent(title)}?';
}

String _zlibUrl(String title, [String base = zlibDefaultBase]) => _urlWith(title, base);

List<Map<String, dynamic>> _buyLinks(String title, {String url = '', String base = zlibDefaultBase}) {
  final String q = Uri.encodeComponent(title);
  final List<Map<String, dynamic>> links = <Map<String, dynamic>>[
    <String, dynamic>{'name': 'Z-Library', 'url': _urlWith(title, base)},
    if (url.isNotEmpty)
      <String, dynamic>{'name': '豆瓣', 'url': url}
    else
      <String, dynamic>{'name': '豆瓣搜', 'url': 'https://search.douban.com/book/subject_search?search_text=$q'},
    <String, dynamic>{'name': '京东搜', 'url': 'https://search.jd.com/Search?keyword=$q'},
    <String, dynamic>{'name': '当当搜', 'url': 'https://search.dangdang.com/?key=$q'},
    <String, dynamic>{'name': '多抓鱼', 'url': 'https://www.duozhuayu.com/search/book/$q'},
  ];
  return links;
}

String _fallbackWhy(Map<String, dynamic> item) {
  final String category = _s(item['category'], '其他');
  final double rating = _d(item['rating']);
  if (item['source'] == 'douban' && rating > 0) {
    return '豆瓣 ${rating.toStringAsFixed(1)} 分、${_i(item['votes'])} 人评价，属于$category方向的口碑新书。';
  }
  if (item['source'] == 'zhot') {
    return 'Z-Library 中文热门搜索里靠前的$category，适合作为近期备选。';
  }
  return '按你的书库口味挑出的$category新书《${item['title']}》，和已收藏的方向最接近。';
}

String _metaLine(Map<String, dynamic> item) {
  final String a = cleanAuthor(item['author']);
  if (a.isNotEmpty) return a;
  return cleanText(item['abstract']);
}

String _doubanAuthor(Map<String, dynamic> item) {
  final String abstract = _s(item['abstract']);
  final String first = abstract.split('/').first.trim();
  if (first.isNotEmpty && !RegExp(r'(出版社|出版|ISBN|\d{4}|元|平装|精装)').hasMatch(first) && first.length <= 40) {
    return cleanAuthor(first);
  }
  return '';
}

int _publishedYear(Map<String, dynamic> item) {
  final Iterable<RegExpMatch> matches = RegExp(r'(19[5-9]\d|20[0-4]\d)').allMatches(_s(item['abstract']));
  int best = 0;
  for (final RegExpMatch m in matches) {
    final int y = int.tryParse(m.group(0) ?? '') ?? 0;
    if (y > best) best = y;
  }
  return best;
}

// ------------------------------------------------------------------ 引擎

class LocalEngine {
  LocalEngine(this.store) {
    final Map<String, dynamic>? loaded = store.load();
    _state = _normaliseState(loaded);
    _taste.load(_state['tag_taste'] as List<dynamic>? ?? const <dynamic>[]);
  }

  final StateStore store;
  late Map<String, dynamic> _state;
  final TasteModel _taste = TasteModel();
  final math.Random _rng = math.Random();

  static Map<String, dynamic> _normaliseState(Map<String, dynamic>? raw) {
    final Map<String, dynamic> state = raw ?? <String, dynamic>{};
    final Map<String, dynamic> merged = Map<String, dynamic>.of(defaultSettings);
    merged.addAll(_map(state['settings']));
    state['settings'] = merged;
    state['catalog'] = _maps(state['catalog'] is List ? state['catalog'] : <dynamic>[]);
    final Map<String, dynamic> snap = _map(state['snapshot']);
    snap['zrecommend'] = snap['zrecommend'] is List ? snap['zrecommend'] : <dynamic>[];
    snap['zlib_hot_queries'] = _map(snap['zlib_hot_queries']);
    state['snapshot'] = snap;
    state['douban_pool'] = state['douban_pool'] is List ? state['douban_pool'] : <dynamic>[];
    state['feedback'] = state['feedback'] is List ? state['feedback'] : <dynamic>[];
    state['tag_taste'] = state['tag_taste'] is List ? state['tag_taste'] : <dynamic>[];
    state['booklists'] = _map(state['booklists']);
    if (state['search_cache'] is! Map) {
      final Map<String, List<dynamic>> sc = <String, List<dynamic>>{};
      if (state['search_cache'] is List) {
        for (final dynamic raw in state['search_cache'] as List<dynamic>) {
          final Map<String, dynamic> entry = _map(raw);
          final String kw = _s(entry['keyword']);
          if (kw.isNotEmpty && entry['cards'] is List) sc[kw] = List<dynamic>.of(entry['cards'] as List<dynamic>);
        }
      }
      state['search_cache'] = sc;
    }
    state['downloads'] = state['downloads'] is List ? state['downloads'] : <dynamic>[];
    return state;
  }

  void _persist() {
    _state['tag_taste'] = _taste.toJson();
    store.save(_state);
  }

  Map<String, dynamic> get settings => Map<String, dynamic>.of(_map(_state['settings']));

  int get catalogTotal => _catalogRows.length;

  int get doubanCount => _maps(_state['douban_pool']).length;

  int get booklistCount => _map(_state['booklists']).length;

  int get bookCount => _i(settings['book_count'], 10).clamp(countMin, countMax);

  // ---------------------------------------------------------------- 导入导出

  /// 导入桌面端 `/api/export/bundle` 的返回值（允许带 ok/format 外壳）。
  /// 返回导入摘要。
  Map<String, dynamic> importBundle(Map<String, dynamic> bundle) {
    final Map<String, dynamic> b = bundle['bundle'] is Map ? _map(bundle['bundle']) : bundle;
    final Map<String, dynamic> next = _normaliseState(<String, dynamic>{
      'settings': b['settings'],
      'catalog': b['catalog'],
      'snapshot': b['snapshot'],
      'douban_pool': b['douban_pool'],
      'feedback': b['feedback'],
      'tag_taste': b['tag_taste'],
      'search_cache': b['search_cache'],
      'booklists': <String, dynamic>{
        for (final Map<String, dynamic> item in _maps(b['booklists']))
          if (_s(item['day']).isNotEmpty) _s(item['day']): item,
      },
      'downloads': _state['downloads'],
    });
    _state = next;
    _taste.load(_state['tag_taste'] as List<dynamic>);
    _persist();
    return <String, dynamic>{
      'catalog': (_state['catalog'] as List<dynamic>).length,
      'douban_pool': (_state['douban_pool'] as List<dynamic>).length,
      'feedback': (_state['feedback'] as List<dynamic>).length,
      'booklists': (_state['booklists'] as Map<String, dynamic>).length,
    };
  }

  Map<String, dynamic> exportState() => <String, dynamic>{
        'format': 'daily-books-local-state-v1',
        'settings': settings,
        'catalog': _state['catalog'],
        'snapshot': _state['snapshot'],
        'douban_pool': _state['douban_pool'],
        'feedback': _state['feedback'],
        'tag_taste': _taste.toJson(),
        'booklists': _state['booklists'],
        'search_cache': _state['search_cache'],
      };

  // ---------------------------------------------------------------- 数据读取

  List<Map<String, dynamic>> get _catalogRows => _maps(_state['catalog']);

  List<Map<String, dynamic>> get _snapshotDownloads => _maps(_map(_state['snapshot'])['downloads']);

  List<String> get _libraryTitles => _catalogRows
      .where((Map<String, dynamic> row) => row['origin'] != 'downloads')
      .map((Map<String, dynamic> row) => _s(row['title']))
      .where((String t) => t.isNotEmpty)
      .toList(growable: false);

  List<Map<String, dynamic>> get _feedbackRows => _maps(_state['feedback']);

  Set<String> _ownedKeys() {
    final Set<String> keys = <String>{};
    for (final Map<String, dynamic> row in <Map<String, dynamic>>[..._catalogRows, ..._snapshotDownloads]) {
      final String title = _s(row['title']);
      final String key = coreKey(title);
      if (key.isNotEmpty) keys.add(key);
      final String root = coreKey(cleanText(title).split(RegExp(r'[:：]')).first);
      if (root.length >= 3) keys.add(root);
    }
    return keys;
  }

  bool _isOwned(String title, Set<String> owned) {
    final String key = coreKey(title);
    if (key.isEmpty) return true;
    if (owned.contains(key)) return true;
    for (final String other in owned) {
      if (other.length >= 3 && (other.contains(key) || key.contains(other))) return true;
    }
    return false;
  }

  Set<String> _dislikedKeys() {
    return _feedbackRows
        .where((Map<String, dynamic> f) => f['verdict'] == 'dislike')
        .map((Map<String, dynamic> f) => _s(f['title_key']))
        .where((String k) => k.isNotEmpty)
        .toSet();
  }

  Map<String, double> _familyBias() {
    final Map<String, Map<String, int>> counts = <String, Map<String, int>>{};
    for (final Map<String, dynamic> f in _feedbackRows) {
      final String family = _s(f['family']);
      if (family.isEmpty) continue;
      final String verdict = _s(f['verdict']);
      counts.putIfAbsent(family, () => <String, int>{});
      counts[family]![verdict] = (counts[family]![verdict] ?? 0) + 1;
    }
    final Map<String, double> bias = <String, double>{};
    counts.forEach((String family, Map<String, int> c) {
      double factor = 1.0;
      factor *= math.pow(1.15, c['like'] ?? 0);
      factor *= math.pow(0.8, c['dislike'] ?? 0);
      bias[family] = factor.clamp(0.5, 1.8).toDouble();
    });
    return bias;
  }

  Map<String, double> _familyWeights(Map<String, double> bias) {
    final Map<String, double> weights = <String, double>{};
    for (final String family in familyOrder) {
      final double base = interestWeights[family] ?? 0;
      if (base <= 0) continue;
      weights[family] = base * (bias[family] ?? 1.0);
    }
    return weights;
  }

  Map<String, int> _familyFeedbackCounts() {
    final Map<String, int> counts = <String, int>{};
    for (final Map<String, dynamic> f in _feedbackRows) {
      final String family = _s(f['family']);
      if (family.isEmpty) continue;
      counts[family] = (counts[family] ?? 0) + 1;
    }
    return counts;
  }

  Set<String> _likedAuthors() {
    final Set<String> titles = _feedbackRows
        .where((Map<String, dynamic> f) => f['verdict'] == 'like')
        .map((Map<String, dynamic> f) => _s(f['title']))
        .where((String t) => t.isNotEmpty)
        .toSet();
    final Set<String> out = <String>{};
    for (final Map<String, dynamic> row in _catalogRows) {
      if (titles.contains(_s(row['title']))) {
        final String a = _s(row['author']);
        if (a.isNotEmpty) out.add(a);
      }
    }
    return out;
  }

  // ---------------------------------------------------------------- 配额

  Map<String, int> _allocateByWeights(int want, Map<String, double> weights, Map<String, double> bias) {
    if (want <= 0 || weights.isEmpty) return <String, int>{};
    final double total = weights.values.fold(0.0, (double a, double b) => a + b);
    final double sum = total == 0 ? 1.0 : total;
    final Map<String, double> raw = <String, double>{
      for (final MapEntry<String, double> e in weights.entries) e.key: want * e.value / sum,
    };
    final Map<String, int> quota = <String, int>{
      for (final MapEntry<String, double> e in raw.entries) e.key: e.value.floor(),
    };
    int remainder = want - quota.values.fold(0, (int a, int b) => a + b);
    bool eligible(String family) => _d(bias[family], 1.0) >= remainderBiasMin;
    final List<String> order = raw.keys.toList()
      ..sort((String a, String b) {
        final int c = (raw[b]! - raw[b]!.floor()).compareTo(raw[a]! - raw[a]!.floor());
        if (c != 0) return c;
        return weights[b]!.compareTo(weights[a]!);
      });
    final List<String> eligibleOrder = order.where(eligible).toList();
    final List<String> pool = eligibleOrder.isNotEmpty ? eligibleOrder : order;
    for (final String family in pool) {
      if (remainder <= 0) break;
      quota[family] = (quota[family] ?? 0) + 1;
      remainder--;
    }
    while (remainder > 0) {
      String best = weights.keys.first;
      for (final String f in weights.keys) {
        if (weights[f]! > (weights[best] ?? 0)) best = f;
      }
      quota[best] = (quota[best] ?? 0) + 1;
      remainder--;
    }
    quota.removeWhere((String _, int count) => count <= 0);
    return quota;
  }

  Map<String, int> _allocateFamilyQuota(int want, Map<String, double> weights, Map<String, double> bias, double explore) {
    final int w = math.max(countMin, want);
    if (weights.isEmpty) return <String, int>{};
    final double ex = explore.clamp(0.0, 0.5).toDouble();
    final int exploreSlots = (w * ex).round();
    final int mainWant = math.max(0, w - exploreSlots);
    final Map<String, int> quota = _allocateByWeights(mainWant, weights, bias);
    if (exploreSlots > 0) {
      final Map<String, int> counts = _familyFeedbackCounts();
      final List<String> order = weights.keys.toList()
        ..sort((String a, String b) {
          int c = (counts[a] ?? 0).compareTo(counts[b] ?? 0);
          if (c != 0) return c;
          c = weights[a]!.compareTo(weights[b]!);
          if (c != 0) return c;
          return a.compareTo(b);
        });
      for (final String family in order.take(exploreSlots)) {
        quota[family] = (quota[family] ?? 0) + 1;
      }
    }
    quota.removeWhere((String _, int count) => count <= 0);
    return quota;
  }

  int _doubanQuota(int want) => math.max(1, (math.max(1, want) * doubanShare).ceil());

  Map<String, double> get _tagPrior => _taste.libraryPrior(
        _catalogRows.where((Map<String, dynamic> row) => row['origin'] != 'downloads').toList(growable: false),
      );

  // ---------------------------------------------------------------- 候选构建

  List<Map<String, dynamic>> _buildOnlineCandidates(
      List<Map<String, dynamic>>? zrecommend, Map<String, dynamic> hotQueries,
      Set<String> owned, Set<String> excluded) {
    final List<Map<String, dynamic>> zrec = <Map<String, dynamic>>[];
    final Set<String> seenRec = <String>{};
    final List<Map<String, dynamic>> recs = _maps(zrecommend);
    for (int rank = 0; rank < recs.length; rank++) {
      final Map<String, dynamic> item = recs[rank];
      final String rawTitle = cleanText(item['title']);
      if (rawTitle.isEmpty || isExplicitAdult(rawTitle)) continue;
      if (_isOwned(rawTitle, owned) || bigBox.hasMatch(rawTitle)) continue;
      final String key = coreKey(rawTitle);
      if (key.isEmpty || seenRec.contains(key) || excluded.contains(key)) continue;
      final String cat = primaryCategory(categoryTitle(rawTitle));
      if (cat == '其他') continue;
      seenRec.add(key);
      final String title = displayTitle(rawTitle);
      final String author = cleanAuthor(item['author']).isNotEmpty
          ? cleanAuthor(item['author'])
          : (authorHints[title] ?? '');
      final double score = 3.0 + 2.1 * familyWeight(cat);
      zrec.add(<String, dynamic>{
        'title': title, 'raw_title': rawTitle, 'author': author,
        'source': 'zrec', 'source_label': sourceLabel['zrec'], 'category': cat,
        'family': familyOf(cat), 'score': double.parse(score.toStringAsFixed(3)),
        'key': key, 'rec_rank': rank, 'rating': 0.0, 'votes': 0, 'url': '',
        'note': 'Z-Recommend 按账号口味算出的新书；对口方向：$cat',
      });
    }

    final Set<String> knownAuthors = <String>{};
    for (final Map<String, dynamic> item in _maps(zrecommend)) {
      final String a = cleanAuthor(item['author']);
      if (a.isNotEmpty) knownAuthors.add(a);
    }

    final List<Map<String, dynamic>> zhot = <Map<String, dynamic>>[];
    final Set<String> seenHot = <String>{};
    for (final List<dynamic> plan in _iterQueries(hotQueries)) {
      final String query = plan[0] as String;
      final Set<String> allowed = plan[1] as Set<String>;
      final String label = plan[2] as String;
      final List<Map<String, dynamic>> items = _maps(hotQueries[query]);
      for (int idx = 0; idx < items.length && idx < 10; idx++) {
        final int rawRank = idx + 1;
        final Map<String, dynamic> item = items[idx];
        final String rawTitle = cleanText(item['title']);
        final String title = displayTitle(rawTitle);
        if (title.isEmpty || isExplicitAdult(rawTitle)) continue;
        if (!<String>['chinese', 'zh', '中文'].contains(_s(item['language']).toLowerCase())) continue;
        final double rating = _d(item['rating']);
        if (rating < 4.5) continue;
        if (_isOwned(rawTitle, owned) || hotBanned.hasMatch(title) || baitTitle.hasMatch(title) || title.length > 38) continue;
        String author = cleanAuthor(item['author']);
        if (author.isNotEmpty && collectionAuthors.any((String name) => author.contains(name))) continue;
        final String cat = primaryCategory(categoryTitle(rawTitle));
        if (!allowed.contains(cat)) continue;
        final String key = coreKey(rawTitle);
        if (key.isEmpty || seenHot.contains(key) || seenRec.contains(key) || excluded.contains(key)) continue;
        seenHot.add(key);
        if (author.isEmpty) author = authorHints[title] ?? '';
        final double rankBonus = math.max(0.0, 0.45 - 0.025 * (rawRank - 1));
        final double authorBonus = (author.isNotEmpty && knownAuthors.contains(author)) ? 0.08 : 0.0;
        final double score = 3.3 + 2.1 * familyWeight(cat) + rankBonus + (rating >= 4.9 ? 0.15 : 0.0) + authorBonus;
        zhot.add(<String, dynamic>{
          'title': title, 'raw_title': rawTitle, 'author': author,
          'source': 'zhot', 'source_label': sourceLabel['zhot'], 'category': cat,
          'family': familyOf(cat), 'score': double.parse(score.toStringAsFixed(3)), 'key': key,
          'rec_rank': rawRank, 'rating': rating, 'votes': 0, 'url': '',
          'note': 'Z-Library 搜索「$query」按热度排第 $rawRank；对口方向：$cat',
          'why': 'Z-Library 搜索「$query」按热度排第 $rawRank',
        });
      }
    }
    final Map<String, Map<String, dynamic>> hotByKey = <String, Map<String, dynamic>>{};
    for (final Map<String, dynamic> item in zhot) {
      final String key = item['key'] as String;
      final Map<String, dynamic>? current = hotByKey[key];
      if (current == null || _d(item['score']) > _d(current['score'])) hotByKey[key] = item;
    }
    final List<Map<String, dynamic>> zhSorted = hotByKey.values.toList()
      ..sort((Map<String, dynamic> a, Map<String, dynamic> b) {
        final int c = _d(b['score']).compareTo(_d(a['score']));
        if (c != 0) return c;
        final int r = _i(a['rec_rank'], 999).compareTo(_i(b['rec_rank'], 999));
        if (r != 0) return r;
        return _s(a['title']).compareTo(_s(b['title']));
      });
    return <Map<String, dynamic>>[...zrec, ...zhSorted];
  }

  static List<List<dynamic>> _iterQueries(Map<String, dynamic> queries) {
    final List<List<dynamic>> plan = <List<dynamic>>[];
    final Set<String> used = <String>{};
    for (final String q in hotQueries) {
      if (queries.containsKey(q)) {
        plan.add(<dynamic>[q, hotAllowed[q] ?? <String>{}, q]);
        used.add(q);
      }
    }
    for (final String query in queries.keys) {
      if (used.contains(query) || queries[query] is! List) continue;
      if (hotRelaxed.containsKey(query)) {
        plan.add(<dynamic>[query, hotRelaxed[query]!, query]);
      } else if (hotAllowed.containsKey(query)) {
        plan.add(<dynamic>[query, hotAllowed[query]!, query]);
      }
    }
    return plan;
  }

  static List<String> _searchKeywords(List<String> libraryTitles, Set<String> likedAuthors, List<String> wantedFamilies) {
    final Map<String, int> counts = <String, int>{};
    for (final String title in libraryTitles) {
      final String fam = familyOf(primaryCategory(categoryTitle(title)));
      counts[fam] = (counts[fam] ?? 0) + 1;
    }
    final List<String> families = List<String>.of(wantedFamilies);
    final List<MapEntry<String, int>> sortedCounts = counts.entries.toList()
      ..sort((MapEntry<String, int> a, MapEntry<String, int> b) => b.value.compareTo(a.value));
    for (final MapEntry<String, int> e in sortedCounts) {
      if (familyOrder.contains(e.key) && !families.contains(e.key)) families.add(e.key);
    }
    final List<String> words = <String>[];
    final List<List<String>?> pools = families.map((String f) => searchGenres[f]).toList();
    final int depth = pools.fold(0, (int m, List<String>? p) => math.max(m, p?.length ?? 0));
    for (int index = 0; index < depth; index++) {
      for (final List<String>? pool in pools) {
        if (pool != null && index < pool.length) words.add(pool[index]);
      }
    }
    if (likedAuthors.isNotEmpty) {
      final List<String> sorted = likedAuthors.toList()..sort();
      words.addAll(sorted);
    }
    final Set<String> seen = <String>{};
    final List<String> out = <String>[];
    for (final String word in words) {
      if (word.isNotEmpty && seen.add(word)) out.add(word);
    }
    return out.take(math.max(1, searchMaxQueries)).toList(growable: false);
  }

  List<Map<String, dynamic>> _buildSearchCandidates(List<String> keywords, Set<String> owned,
      Set<String> excluded, Set<String> knownKeys) {
    final Map<String, List<dynamic>> cache = <String, List<dynamic>>{};
    _map(_state['search_cache']).forEach((String k, dynamic v) {
      if (v is List) cache[k] = v;
    });
    final List<Map<String, dynamic>> out = <Map<String, dynamic>>[];
    for (final String keyword in keywords) {
      final List<dynamic> cards = cache[keyword] ?? const <dynamic>[];
      int rank = 0;
      for (final dynamic rawCard in cards) {
        rank++;
        if (rawCard is! Map) continue;
        final Map<String, dynamic> card = _map(rawCard);
        final String rawTitle = cleanText(card['title']);
        final String title = displayTitle(rawTitle);
        if (title.isEmpty || isExplicitAdult(rawTitle)) continue;
        if (!searchLangOk.contains(_s(card['language']).toLowerCase())) continue;
        final double rating = _d(card['rating']);
        if (rating < searchMinRating) continue;
        if (_isOwned(rawTitle, owned) || hotBanned.hasMatch(title) || baitTitle.hasMatch(title) || bigBox.hasMatch(title)) continue;
        if (title.length > 38) continue;
        String author = cleanAuthor(card['author']);
        if (author.isNotEmpty && collectionAuthors.any((String name) => author.contains(name))) continue;
        final String key = coreKey(rawTitle);
        if (key.isEmpty || excluded.contains(key) || knownKeys.contains(key)) continue;
        final String cat = primaryCategory(categoryTitle(rawTitle));
        if (cat == '其他' || familyOf(cat) == 'other') continue;
        knownKeys.add(key);
        final double score = 3.2 + 2.1 * familyWeight(cat) + math.max(0.0, 0.3 - 0.02 * (rank - 1)) + (rating >= 4.9 ? 0.15 : 0.0);
        out.add(<String, dynamic>{
          'title': title, 'raw_title': rawTitle, 'author': author,
          // v3.10 AC6-a4：来源只写「Z-Library 搜索」，搜索词收进 why，不当来源展示。
          'source': 'zsearch', 'source_label': sourceLabel['zsearch'],
          'category': cat, 'family': familyOf(cat), 'score': double.parse(score.toStringAsFixed(3)),
          'key': key, 'rec_rank': rank, 'rating': rating, 'votes': 0, 'url': '',
          'note': 'Z-Library 搜索「$keyword」第 $rank 条；对口方向：$cat',
          'why': 'Z-Library 搜索「$keyword」第 $rank 条',
        });
      }
    }
    return out;
  }

  List<Map<String, dynamic>> _buildDoubanCandidates(Set<String> owned, Set<String> excluded, int currentYear) {
    final List<Map<String, dynamic>> out = <Map<String, dynamic>>[];
    for (final Map<String, dynamic> item in _maps(_state['douban_pool'])) {
      final String title = cleanText(item['title']);
      final String key = coreKey(title);
      if (key.isEmpty || excluded.contains(key) || _isOwned(title, owned)) continue;
      final double rating = _d(item['rating']);
      final int votes = _i(item['votes']);
      if (rating < doubanMinRating || votes < doubanMinVotes) continue;
      String cat = primaryCategory('${categoryTitle(title)} ${_s(item['abstract'])}');
      if (cat == '其他') cat = _doubanCategory(item);
      final String family = familyOf(cat);
      if (family == 'other') continue;
      final double quality = ((rating - 7.0) / 2.0).clamp(0.0, 1.0).toDouble();
      final double heat = (math.log(math.max(votes, 1)) / math.ln10 / 4.5).clamp(0.0, 1.0).toDouble();
      final int year = _publishedYear(item);
      final double recency = year > 0
          ? ((year - 2012) / math.max(1, currentYear - 2012)).clamp(0.0, 1.0).toDouble()
          : 0.0;
      final double steady = (_i(item['streak']) / 4.0).clamp(0.0, 1.0).toDouble() * 0.15;
      final double score = 2.0 + 1.6 * familyWeight(cat) + 1.2 * quality + 0.8 * heat + 0.6 * recency + steady;
      final List<String> noteBits = <String>[];
      final List<dynamic> sections = (item['sections'] is List ? item['sections'] as List : <dynamic>[])
          .where((dynamic s) => _s(s) != '全部').toList();
      if (sections.isNotEmpty) {
        noteBits.add('豆瓣${sections.take(2).map((dynamic s) => _s(s)).join('、')}');
      }
      if (rating > 0) noteBits.add('★${rating.toStringAsFixed(1)}（$votes人评价）');
      if (_i(item['streak']) >= 2) noteBits.add('连续上榜 ${_i(item['streak'])} 个月');
      out.add(<String, dynamic>{
        'title': title, 'raw_title': title, 'author': _doubanAuthor(item),
        'url': _s(item['url']), 'abstract': _s(item['abstract']),
        'source': 'douban', 'source_label': sourceLabel['douban'],
        'category': cat, 'family': family, 'score': double.parse(score.toStringAsFixed(3)), 'key': key,
        'rating': rating, 'votes': votes,
        'tags': item['tags'] is List ? item['tags'] : <dynamic>[],
        'rec_rank': 999,
        'note': noteBits.isNotEmpty ? noteBits.join('；') : '豆瓣热榜；对口方向：$cat',
      });
    }
    return out;
  }

  static String _doubanCategory(Map<String, dynamic> item) {
    final List<dynamic> candidates = <dynamic>[
      ...(item['sections'] is List ? item['sections'] as List : <dynamic>[]),
      ...(item['tags'] is List ? item['tags'] as List : <dynamic>[]),
    ];
    for (final dynamic raw in candidates) {
      final String key = _s(raw).replaceFirst(RegExp(r'^标签·'), '');
      if (doubanFamily.containsKey(key)) return familyToCategory[doubanFamily[key]] ?? '其他';
    }
    return '其他';
  }

  List<Map<String, dynamic>> _candidateRatings(Map<String, dynamic> item) {
    final List<Map<String, dynamic>> ratings = <Map<String, dynamic>>[];
    final double rating = _d(item['rating']);
    final String source = _s(item['source']);
    if (rating > 0) {
      if (source == 'douban') {
        ratings.add(<String, dynamic>{'source': 'douban', 'score': double.parse(math.min(rating, 10.0).toStringAsFixed(2))});
      } else {
        ratings.add(<String, dynamic>{
          'source': 'zlib', 'score': double.parse(math.min(rating / 5.0 * 10.0, 10.0).toStringAsFixed(2)),
        });
      }
    }
    if (source != 'douban') {
      final String key = _s(item['key']);
      if (key.isNotEmpty) {
        for (final Map<String, dynamic> d in _maps(_state['douban_pool'])) {
          if (coreKey(_s(d['title'])) == key) {
            final double dr = _d(d['rating']);
            if (dr > 0) {
              ratings.add(<String, dynamic>{'source': 'douban', 'score': double.parse(math.min(dr, 10.0).toStringAsFixed(2))});
            }
            break;
          }
        }
      }
    }
    return ratings;
  }

  List<Map<String, dynamic>> _annotate(List<Map<String, dynamic>> items, Map<String, double> prior, int seed) {
    final math.Random rng = math.Random(seed);
    for (final Map<String, dynamic> item in items) {
      final List<TagWeight> tagList = tagBook(
        _s(item['title']), author: _s(item['author']), category: _s(item['category']),
      );
      item['tags'] = tagList.map((TagWeight t) => t.toJson()).toList(growable: false);
      final List<Map<String, dynamic>> ratings = _candidateRatings(item);
      item['ratings'] = ratings;
      final double composite = compositeScore(ratings);
      item['composite'] = composite;
      final double sampled = _taste.scoreTags(tagList, prior: prior, rng: rng);
      item['taste'] = double.parse(sampled.toStringAsFixed(3));
      final double base = _d(item['score']);
      item['base_score'] = double.parse(base.toStringAsFixed(3));
      item['score'] = double.parse(
        (base * (0.5 + tasteWeight * sampled) * (1.0 + compositeBonus * composite / 10.0)).toStringAsFixed(3),
      );
    }
    return items;
  }

  // ---------------------------------------------------------------- 历史与选书

  Map<String, List<String>> _loadHistory(String day) {
    final Map<String, List<String>> history = <String, List<String>>{};
    final int todayOrd = _dayOrdinal(day);
    final Map<String, dynamic> lists = _map(_state['booklists']);
    final List<String> days = lists.keys.where((String d) => d.compareTo(day) <= 0).toList()..sort((String a, String b) => b.compareTo(a));
    for (final String d in days.take(historyKeepDays * 2)) {
      if (todayOrd - _dayOrdinal(d) > historyKeepDays) continue;
      final Map<String, dynamic> payload = _map(lists[d]);
      for (final Map<String, dynamic> book in _maps(payload['books'])) {
        final String key = coreKey(_s(book['title']));
        if (key.isNotEmpty) history.putIfAbsent(key, () => <String>[]).add(d);
      }
    }
    return history;
  }

  static double _recencyPenalty(String key, Map<String, List<String>> history, String day) {
    final int todayOrd = _dayOrdinal(day);
    int minDelta = 1 << 30;
    for (final String raw in history[key] ?? const <String>[]) {
      final int delta = todayOrd - _dayOrdinal(raw);
      if (delta > 0 && delta <= 21 && delta < minDelta) minDelta = delta;
    }
    if (minDelta == (1 << 30)) return 0.0;
    if (minDelta <= 1) return 0.45;
    if (minDelta <= 3) return 0.40;
    if (minDelta <= 7) return 0.25;
    if (minDelta <= 14) return 0.12;
    return 0.05;
  }

  static int _stringHash(String s) {
    int h = 2166136261;
    for (final int code in s.codeUnits) {
      h ^= code;
      h = (h * 16777619) & 0x7fffffff;
    }
    return h;
  }

  static double _adjustedScore(Map<String, dynamic> item, String day, Map<String, List<String>> history, Map<String, double> jitterCache) {
    final double base = _d(item['score']);
    double jitter;
    if (item['source'] == 'zhot') {
      jitter = 0.0;
    } else {
      final String k = '$day|${item['source']}|${item['key']}';
      double? cached = jitterCache[k];
      if (cached == null) {
        final math.Random r = math.Random(_stringHash(k));
        cached = r.nextDouble() * 0.1 - 0.05;
        jitterCache[k] = cached;
      }
      jitter = cached;
    }
    final double penalty = _recencyPenalty(_s(item['key']), history, day) * base;
    return math.max(base + jitter - penalty, base * recencyFloor);
  }

  List<Map<String, dynamic>> _chooseBooks(List<Map<String, dynamic>> personalized,
      List<Map<String, dynamic>> douban, Map<String, List<String>> history, String day, int want,
      Map<String, double> weights, Map<String, double> bias) {
    final int w = math.max(countMin, want);
    final Map<String, int> quota = _allocateFamilyQuota(w, weights, bias, _d(settings['explore_ratio'], 0.2));
    final Map<String, double> jitterCache = <String, double>{};
    double adj(Map<String, dynamic> item) => _adjustedScore(item, day, history, jitterCache);
    int cmp(Map<String, dynamic> a, Map<String, dynamic> b) {
      int c = adj(b).compareTo(adj(a));
      if (c != 0) return c;
      c = _i(a['rec_rank'], 999).compareTo(_i(b['rec_rank'], 999));
      if (c != 0) return c;
      return _s(a['title']).compareTo(_s(b['title']));
    }

    final Map<String, List<Map<String, dynamic>>> byFamily = <String, List<Map<String, dynamic>>>{};
    for (final Map<String, dynamic> item in List<Map<String, dynamic>>.of(personalized)..sort(cmp)) {
      byFamily.putIfAbsent(_s(item['family'], 'other'), () => <Map<String, dynamic>>[]).add(item);
    }
    final Map<String, List<Map<String, dynamic>>> doubanByFamily = <String, List<Map<String, dynamic>>>{};
    for (final Map<String, dynamic> item in List<Map<String, dynamic>>.of(douban)..sort(cmp)) {
      doubanByFamily.putIfAbsent(_s(item['family'], 'other'), () => <Map<String, dynamic>>[]).add(item);
    }

    final List<Map<String, dynamic>> chosen = <Map<String, dynamic>>[];
    final Set<String> chosenKeys = <String>{};
    final Map<String, int> usedFamilies = <String, int>{};
    int doubanLeft = _doubanQuota(w);

    void take(Map<String, dynamic> item) {
      chosen.add(item);
      chosenKeys.add(_s(item['key']));
      final String fam = _s(item['family'], 'other');
      usedFamilies[fam] = (usedFamilies[fam] ?? 0) + 1;
    }

    bool takeDouban(Map<String, dynamic> item) {
      if (doubanLeft <= 0 || chosenKeys.contains(item['key'])) return false;
      if (_s(item['family'], 'other') == 'webnovel') return false;
      take(item);
      doubanLeft--;
      return true;
    }

    final List<String> order = quota.keys.toList()
      ..sort((String a, String b) {
        int c = (quota[b] ?? 0).compareTo(quota[a] ?? 0);
        if (c != 0) return c;
        return (weights[b] ?? 0).compareTo(weights[a] ?? 0);
      });
    for (final String family in order) {
      final int need = quota[family] ?? 0;
      for (final Map<String, dynamic> item in byFamily[family] ?? const <Map<String, dynamic>>[]) {
        if ((usedFamilies[family] ?? 0) >= need) break;
        if (!chosenKeys.contains(item['key'])) take(item);
      }
      if ((usedFamilies[family] ?? 0) < need && family != 'webnovel') {
        for (final Map<String, dynamic> item in doubanByFamily[family] ?? const <Map<String, dynamic>>[]) {
          if ((usedFamilies[family] ?? 0) >= need || doubanLeft <= 0) break;
          takeDouban(item);
        }
      }
    }
    if (chosen.length < w) {
      for (final Map<String, dynamic> item in List<Map<String, dynamic>>.of(personalized)..sort(cmp)) {
        if (chosen.length >= w) break;
        if (!chosenKeys.contains(item['key'])) take(item);
      }
    }
    if (chosen.length < w) {
      for (final Map<String, dynamic> item in List<Map<String, dynamic>>.of(douban)..sort(cmp)) {
        if (chosen.length >= w || doubanLeft <= 0) break;
        takeDouban(item);
      }
    }
    return chosen.take(w).toList(growable: false);
  }

  // ---------------------------------------------------------------- 输出

  Map<String, dynamic> _toBook(Map<String, dynamic> item) {
    final String title = _s(item['title']);
    final String source = _s(item['source']);
    final double rating = _d(item['rating']);
    final Map<String, dynamic> book = <String, dynamic>{
      'title': title,
      'author': cleanAuthor(item['author']),
      'source': source,
      'source_label': _s(item['source_label']),
      'category': _s(item['category'], '其他'),
      'family': _s(item['family'], 'other'),
      'tags': item['tags'] is List ? item['tags'] : <dynamic>[],
      'key': _s(item['key']),
      'taste': item['taste'],
      'rating': double.parse(rating.toStringAsFixed(1)),
      'rating_scale': source == 'douban' ? 10 : 5,
      'composite': double.parse(_d(item['composite']).toStringAsFixed(2)),
      'ratings': item['ratings'] is List ? item['ratings'] : <dynamic>[],
      'votes': _i(item['votes']),
      'note': _s(item['note']),
      'why': _s(item['why']),
      'why_source': _s(item['why_source'], 'template'),
      'zlib_url': _zlibUrl(title),
      'buy_links': _buyLinks(title, url: _s(item['url'])),
      'meta': _metaLine(item),
    };
    if (book['why'] == '') book['why'] = _fallbackWhy(book);
    return book;
  }

  List<Map<String, dynamic>> _enrichWhy(List<Map<String, dynamic>> books) {
    for (final Map<String, dynamic> book in books) {
      if (_s(book['why']).isEmpty) {
        book['why'] = _fallbackWhy(book);
        book['why_source'] = 'template';
      }
    }
    return books;
  }

  // ---------------------------------------------------------------- 生成流程

  Map<String, dynamic> _buildWithPool(int count) {
    final int want = count.clamp(countMin, countMax);
    final String day = _today();
    final Set<String> owned = _ownedKeys();
    final Set<String> excluded = _dislikedKeys();
    final Map<String, double> bias = _familyBias();
    final Map<String, double> weights = _familyWeights(bias);
    final Map<String, dynamic> snap = _map(_state['snapshot']);
    final List<Map<String, dynamic>> online = _buildOnlineCandidates(
      _maps(snap['zrecommend']), _map(snap['zlib_hot_queries']), owned, excluded,
    );
    final List<Map<String, dynamic>> personalized = List<Map<String, dynamic>>.of(online);

    final double explore = _d(settings['explore_ratio'], 0.2);
    final Map<String, int> quota = _allocateFamilyQuota(want, weights, bias, explore);
    final Map<String, int> supplied = <String, int>{};
    for (final Map<String, dynamic> item in personalized) {
      final String fam = _s(item['family'], 'other');
      supplied[fam] = (supplied[fam] ?? 0) + 1;
    }
    final List<String> gaps = quota.keys.where((String f) => (supplied[f] ?? 0) < (quota[f] ?? 0)).toList()
      ..sort((String a, String b) => ((quota[b] ?? 0) - (supplied[b] ?? 0)).compareTo((quota[a] ?? 0) - (supplied[a] ?? 0)));
    if (gaps.isNotEmpty) {
      final List<String> keywords = _searchKeywords(_libraryTitles, _likedAuthors(), gaps);
      final Set<String> known = personalized.map((Map<String, dynamic> item) => _s(item['key'])).toSet();
      final List<Map<String, dynamic>> extra = _buildSearchCandidates(keywords, owned, excluded, known);
      if (extra.isNotEmpty) personalized.addAll(extra);
    }

    final List<Map<String, dynamic>> douban = _buildDoubanCandidates(owned, excluded, DateTime.now().year);
    final int seedP = _stringHash('$day|p');
    final int seedD = _stringHash('$day|d');
    _annotate(personalized, _tagPrior, seedP);
    _annotate(douban, _tagPrior, seedD);

    final Map<String, List<String>> history = _loadHistory(day);
    final List<Map<String, dynamic>> chosen = _chooseBooks(personalized, douban, history, day, want, weights, bias);
    final Set<String> chosenKeys = chosen.map((Map<String, dynamic> item) => _s(item['key'])).toSet();
    final List<Map<String, dynamic>> poolSource = <Map<String, dynamic>>[...personalized, ...douban]
      ..sort((Map<String, dynamic> a, Map<String, dynamic> b) => _d(b['score']).compareTo(_d(a['score'])));
    final List<Map<String, dynamic>> pool = poolSource
        .where((Map<String, dynamic> item) => !chosenKeys.contains(_s(item['key'])))
        .take(want * poolFactor)
        .toList(growable: false);
    return <String, dynamic>{
      'books': chosen.map(_toBook).toList(growable: false),
      'pool': pool.map(_toBook).toList(growable: false),
    };
  }

  void _saveBooklist(String day, List<Map<String, dynamic>> books, List<Map<String, dynamic>> pool) {
    final Map<String, dynamic> lists = _map(_state['booklists']);
    lists[day] = <String, dynamic>{'day': day, 'count': books.length, 'books': books, 'pool': pool};
    // 只保留最近 90 天，状态文件不膨胀
    if (lists.length > 90) {
      final List<String> keys = lists.keys.toList()..sort();
      for (final String old in keys.take(lists.length - 90)) {
        lists.remove(old);
      }
    }
    _state['booklists'] = lists;
  }

  Map<String, dynamic> generate([int? count]) {
    final int want = (count ?? _i(settings['book_count'], 10)).clamp(countMin, countMax);
    final String day = _today();
    final Map<String, dynamic> built = _buildWithPool(want);
    final List<Map<String, dynamic>> books = _enrichWhy(_maps(built['books']));
    final List<Map<String, dynamic>> pool = _maps(built['pool']);
    _saveBooklist(day, books, pool);
    _persist();
    return <String, dynamic>{'day': day, 'count': books.length, 'books': books};
  }

  Map<String, dynamic> todayBooklist([int? count]) {
    final int want = (count ?? _i(settings['book_count'], 10)).clamp(countMin, countMax);
    final String day = _today();
    final Map<String, dynamic>? cached = _state['booklists'] is Map ? _map(_map(_state['booklists'])[day]) : null;
    if (cached == null || _maps(cached['books']).isEmpty) return generate(want);
    final List<Map<String, dynamic>> books = _maps(cached['books']);
    if (books.length >= want) {
      return <String, dynamic>{'day': day, 'count': books.length, 'books': books};
    }
    final List<Map<String, dynamic>> pool = _maps(cached['pool']);
    final Set<String> used = books.map((Map<String, dynamic> b) => _s(b['key'])).toSet();
    final List<Map<String, dynamic>> added = <Map<String, dynamic>>[];
    for (final Map<String, dynamic> candidate in pool) {
      if (books.length + added.length >= want) break;
      final String key = _s(candidate['key']);
      if (key.isEmpty || used.contains(key)) continue;
      used.add(key);
      added.add(Map<String, dynamic>.of(candidate));
    }
    if (added.isNotEmpty) {
      _enrichWhy(added);
      books.addAll(added);
      _saveBooklist(day, books, pool);
      _persist();
    }
    return <String, dynamic>{'day': day, 'count': books.length, 'books': books};
  }

  Map<String, dynamic> reshuffle([int? count]) {
    final String day = _today();
    final Map<String, dynamic> data = _map(_map(_state['booklists'])[day]);
    if (data.isEmpty || _maps(data['pool']).isEmpty) return generate(count);
    final List<Map<String, dynamic>> books = _maps(data['books']);
    final List<Map<String, dynamic>> pool = _maps(data['pool']);
    final int want = (count ?? _i(data['count'], _i(settings['book_count'], 10))).clamp(countMin, countMax);
    final Set<String> liked = _feedbackRows
        .where((Map<String, dynamic> f) => f['verdict'] == 'like')
        .map((Map<String, dynamic> f) => _s(f['title_key']))
        .where((String k) => k.isNotEmpty)
        .toSet();
    final List<Map<String, dynamic>> kept = books
        .where((Map<String, dynamic> b) => _s(b['key']).isNotEmpty && liked.contains(b['key']))
        .toList(growable: false);
    final Set<String> keptKeys = kept.map((Map<String, dynamic> b) => _s(b['key'])).toSet();
    final List<Map<String, dynamic>> candidates = pool
        .where((Map<String, dynamic> b) => !keptKeys.contains(_s(b['key'])))
        .toList();
    candidates.shuffle(_rng);
    final List<Map<String, dynamic>> picked = <Map<String, dynamic>>[...kept, ...candidates].take(want).toList();
    if (picked.isEmpty) return <String, dynamic>{'day': day, 'count': 0, 'books': <Map<String, dynamic>>[]};
    _enrichWhy(picked);
    _saveBooklist(day, picked, pool);
    _persist();
    return <String, dynamic>{'day': day, 'count': picked.length, 'books': picked};
  }

  Map<String, dynamic> refill({bool onlyRemove = false}) {
    final String day = _today();
    final Map<String, dynamic> data = _map(_map(_state['booklists'])[day]);
    if (data.isEmpty) return generate();
    final List<Map<String, dynamic>> pool = _maps(data['pool']);
    final Set<String> disliked = _dislikedKeys();
    final List<Map<String, dynamic>> books = _maps(data['books'])
        .where((Map<String, dynamic> b) => !disliked.contains(_s(b['key'])))
        .toList();
    final int want = (_i(data['count'], books.length)).clamp(countMin, countMax);
    if (onlyRemove || books.length >= want || pool.isEmpty) {
      _saveBooklist(day, books, pool);
      _persist();
      return <String, dynamic>{'day': day, 'count': books.length, 'books': books};
    }
    final Set<String> used = books.map((Map<String, dynamic> b) => _s(b['key'])).toSet();
    final List<Map<String, dynamic>> added = <Map<String, dynamic>>[];
    for (final Map<String, dynamic> candidate in pool) {
      if (books.length + added.length >= want) break;
      final String key = _s(candidate['key']);
      if (key.isEmpty || used.contains(key) || disliked.contains(key)) continue;
      used.add(key);
      added.add(Map<String, dynamic>.of(candidate));
    }
    if (added.isNotEmpty) {
      _enrichWhy(added);
      books.addAll(added);
    }
    _saveBooklist(day, books, pool);
    _persist();
    return <String, dynamic>{'day': day, 'count': books.length, 'books': books};
  }

  // ---------------------------------------------------------------- 反馈

  Map<String, dynamic> setFeedback(String title, String verdict, {String family = '', String titleKey = ''}) {
    if (verdict != 'like' && verdict != 'dislike') {
      throw ArgumentError('verdict 只能是 like 或 dislike');
    }
    final String key = titleKey.isNotEmpty ? titleKey : coreKey(title);
    if (key.isEmpty) throw ArgumentError('书名不能为空');
    final List<Map<String, dynamic>> rows = List<Map<String, dynamic>>.of(_feedbackRows);
    final Map<String, dynamic> row = <String, dynamic>{
      'title_key': key, 'title': title, 'verdict': verdict, 'family': family,
      'created_at': DateTime.now().millisecondsSinceEpoch / 1000.0,
    };
    final int idx = rows.indexWhere((Map<String, dynamic> f) => f['title_key'] == key);
    if (idx >= 0) {
      rows[idx] = row;
    } else {
      rows.insert(0, row);
    }
    _state['feedback'] = rows;

    String category = '';
    String author = '';
    for (final Map<String, dynamic> c in _catalogRows) {
      final String t = _s(c['title']);
      if (t == title || (title.isNotEmpty && t.contains(title))) {
        category = _s(c['category']);
        author = _s(c['author']);
        break;
      }
    }
    final List<TagWeight> tags = tagBook(title, author: author, category: category);
    final int updated = _taste.update(tags, verdict == 'like');
    final Map<String, dynamic> result = <String, dynamic>{
      'ok': true, 'title_key': key, 'verdict': verdict, 'tags_updated': updated, 'family': family,
    };
    if (verdict == 'dislike') {
      final bool auto = settings['auto_refill'] != false;
      result['auto_refill'] = auto;
      result['booklist'] = refill(onlyRemove: !auto);
    }
    _persist();
    return result;
  }

  List<Map<String, dynamic>> get feedback => _feedbackRows;

  Map<String, dynamic> get biasInfo => <String, dynamic>{
        'family_bias': _familyBias(),
        'disliked': _dislikedKeys().length,
        'tag_bias': _taste.bias(),
      };

  void resetTaste() {
    _taste.reset();
    _persist();
  }

  // ---------------------------------------------------------------- 设置

  void updateSettings(Map<String, dynamic> values) {
    final Map<String, dynamic> s = settings;
    for (final MapEntry<String, dynamic> e in values.entries) {
      if (!defaultSettings.containsKey(e.key)) continue;
      if (e.key == 'book_count') {
        s[e.key] = _i(e.value, 10).clamp(countMin, countMax);
      } else if (e.key == 'explore_ratio') {
        s[e.key] = _d(e.value, 0.2).clamp(0.0, 0.5).toDouble();
      } else if (e.key == 'auto_refill') {
        s[e.key] = e.value == true;
      } else {
        s[e.key] = e.value;
      }
    }
    _state['settings'] = s;
    _persist();
  }

  // ---------------------------------------------------------------- 目录

  List<Map<String, dynamic>> catalogTags() {
    final List<Map<String, dynamic>> rows = _catalogRows;
    final Map<String, int> counts = <String, int>{};
    for (final Map<String, dynamic> row in rows) {
      final String cat = _s(row['category'], '其他');
      counts[cat] = (counts[cat] ?? 0) + 1;
    }
    final List<MapEntry<String, int>> visible = counts.entries
        .where((MapEntry<String, int> e) => !hiddenCategories.contains(e.key))
        .toList()
      ..sort((MapEntry<String, int> a, MapEntry<String, int> b) {
        final int c = b.value.compareTo(a.value);
        return c != 0 ? c : a.key.compareTo(b.key);
      });
    final List<Map<String, dynamic>> out = visible
        .map((MapEntry<String, int> e) => <String, dynamic>{'tag': e.key, 'count': e.value})
        .toList();
    final int total = visible.fold(0, (int acc, MapEntry<String, int> e) => acc + e.value);
    out.add(<String, dynamic>{'tag': '全部', 'count': total});
    return out;
  }

  List<Map<String, dynamic>> catalogFormats() {
    final Set<String> disabled = (settings['format_disabled'] is List ? settings['format_disabled'] as List : <dynamic>[])
        .map((dynamic x) => x.toString().toLowerCase().replaceFirst(RegExp(r'^\.'), ''))
        .toSet();
    final Map<String, int> counts = <String, int>{};
    for (final Map<String, dynamic> row in _catalogRows) {
      final String ext = _s(row['extension']).trim().toLowerCase();
      if (ext.isEmpty || disabled.contains(ext)) continue;
      counts[ext] = (counts[ext] ?? 0) + 1;
    }
    final List<MapEntry<String, int>> entries = counts.entries.toList()
      ..sort((MapEntry<String, int> a, MapEntry<String, int> b) {
        final int c = b.value.compareTo(a.value);
        return c != 0 ? c : a.key.compareTo(b.key);
      });
    final List<Map<String, dynamic>> out = entries
        .map((MapEntry<String, int> e) => <String, dynamic>{'ext': e.key, 'count': e.value})
        .toList();
    final int total = entries.fold(0, (int acc, MapEntry<String, int> e) => acc + e.value);
    out.add(<String, dynamic>{'ext': '', 'count': total});
    return out;
  }

  Map<String, dynamic> catalog({String tag = '', String q = '', int page = 1, int pageSize = 24, String format = '', bool includeHidden = false}) {
    final int safePage = math.max(1, page);
    final int safeSize = pageSize.clamp(1, 120);
    final String t = cleanText(tag);
    final String fmt = cleanText(format);
    final String keyword = cleanText(q).toLowerCase();
    final List<Map<String, dynamic>> rows = _catalogRows.where((Map<String, dynamic> row) {
      final String cat = _s(row['category'], '其他');
      if (!includeHidden && hiddenCategories.contains(cat)) return false;
      if (t.isNotEmpty && t != '全部') {
        if (cat != t) return false;
      }
      if (fmt.isNotEmpty && fmt.toLowerCase() != 'all' && _s(row['extension']).toLowerCase() != fmt.toLowerCase()) return false;
      if (keyword.isNotEmpty) {
        if (!_s(row['title']).toLowerCase().contains(keyword) && !_s(row['author']).toLowerCase().contains(keyword)) return false;
      }
      return true;
    }).toList();
    rows.sort((Map<String, dynamic> a, Map<String, dynamic> b) {
      int c = _d(b['rating']).compareTo(_d(a['rating']));
      if (c != 0) return c;
      c = _s(b['year']).compareTo(_s(a['year']));
      if (c != 0) return c;
      return _i(b['id']).compareTo(_i(a['id']));
    });
    final int total = rows.length;
    final int pages = math.max(1, (total + safeSize - 1) ~/ safeSize);
    final int offset = (safePage - 1) * safeSize;
    final List<Map<String, dynamic>> pageRows = offset >= total ? <Map<String, dynamic>>[] : rows.sublist(offset, math.min(offset + safeSize, total));
    final List<Map<String, dynamic>> books = pageRows.map((Map<String, dynamic> r) {
      final String title = _s(r['title']);
      return <String, dynamic>{
        'title': title,
        'author': _s(r['author']),
        'category': _s(r['category'], '其他'),
        'year': _s(r['year']),
        'publisher': _s(r['publisher']),
        'language': _s(r['language']),
        'extension': _s(r['extension']),
        'rating': double.parse(_d(r['rating']).toStringAsFixed(2)),
        'filesize': _s(r['filesize']),
        'book_id': _s(r['book_id']),
        'zlib_url': _zlibUrl(title),
      };
    }).toList(growable: false);
    return <String, dynamic>{
      'ok': true, 'total': total, 'page': safePage, 'page_size': safeSize, 'pages': pages, 'books': books,
    };
  }
}
