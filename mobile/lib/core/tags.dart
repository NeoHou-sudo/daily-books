/// 多维度标签体系（Python 版 `services/tags.py` 的纯 Dart 移植）。
library;

import 'taxonomy.dart';

class TagWeight {
  const TagWeight(this.dim, this.tag, this.weight);
  final String dim;
  final String tag;
  final double weight;

  String get key => '$dim:$tag';

  Map<String, dynamic> toJson() => <String, dynamic>{'dim': dim, 'tag': tag, 'w': weight};
}

const Map<String, List<List<String>>> dimensionRules = <String, List<List<String>>>{
  'genre': <List<String>>[
    <String>['玄幻', r'玄幻|斗破|完美世界|遮天|辰东|天蚕土豆|大主宰|武动乾坤'],
    <String>['仙侠', r'仙侠|修仙|修真|剑来|凡人|诛仙|飞升|渡劫'],
    <String>['武侠', r'武侠|江湖|金庸|古龙|雪中悍刀行|一刀'],
    <String>['都市', r'都市|重生|官场|职场|总裁|豪门|商战'],
    <String>['历史', r'历史|秦汉|大明|三国|王朝|帝国|唐|宋|明|清|战国'],
    <String>['科幻', r'科幻|三体|沙丘|星际|赛博|宇宙|机器人|未来'],
    <String>['悬疑', r'悬疑|惊悚|恐怖|鬼|盗墓|诡|阴|尸|灵异'],
    <String>['推理', r'推理|侦探|东野圭吾|福尔摩斯|狄仁杰|案件|谋杀'],
    <String>['言情', r'言情|爱情|恋|婚|宠|撩'],
    <String>['军事', r'军事|战争|谍战|抗战|兵|军'],
    <String>['游戏', r'游戏|电竞|副本|系统|无限流|直播'],
    <String>['文学', r'文学|散文|诗歌|小说集|名著|经典'],
    <String>['纪实', r'纪实|传记|回忆录|口述|访谈'],
    <String>['心理', r'心理|情绪|焦虑|治愈|自控'],
  ],
  'tone': <List<String>>[
    <String>['热血', r'热血|爽文|逆袭|升级|战力|称霸|崛起'],
    <String>['黑暗', r'黑暗|恐怖|惊悚|死亡|绝望|血|诡'],
    <String>['治愈', r'治愈|温暖|温柔|日常|小确幸|疗愈'],
    <String>['轻松', r'轻松|搞笑|沙雕|欢乐|逗|萌'],
    <String>['虐心', r'虐|悲剧|遗憾|意难平|be'],
    <String>['沉重', r'沉重|史诗|苦难|时代|战争|灾难'],
    <String>['冷峻', r'冷峻|硬核|理性|纪实|真相'],
    <String>['荒诞', r'荒诞|讽刺|黑色幽默|魔幻现实'],
  ],
  'pace': <List<String>>[
    <String>['快节奏', r'爽文|打脸|无敌|系统|副本|直播|逆袭'],
    <String>['慢热', r'慢热|细腻|铺垫|长线|群像|史诗'],
    <String>['日常流', r'日常|生活|美食|种田|经营|开店'],
    <String>['单元剧', r'单元|短篇|故事集|系列'],
  ],
  'era': <List<String>>[
    <String>['古代', r'古代|朝代|秦汉|唐|宋|明|清|江湖|宫廷|王朝'],
    <String>['民国', r'民国|抗战|旧上海'],
    <String>['现代', r'现代|当代|都市|职场|现实'],
    <String>['未来', r'未来|科幻|星际|赛博|末世'],
    <String>['架空', r'架空|异世界|奇幻|大陆|帝国|魔法'],
  ],
  'audience': <List<String>>[
    <String>['男频', r'男频|男主|兄弟|热血|玄幻|仙侠|武侠|官场|军'],
    <String>['女频', r'女频|女主|爱情|宫廷|宅斗|宠|婚'],
    <String>['青少年', r'青少|校园|青春|成长|少年'],
    <String>['大众', r'通识|入门|科普|大众|历史|心理'],
  ],
  'theme': <List<String>>[
    <String>['成长', r'成长|少年|历练|修行|蜕变|觉醒'],
    <String>['复仇', r'复仇|报仇|清算|雪恨'],
    <String>['权谋', r'权谋|宫斗|朝堂|官场|政治|权术|斗争'],
    <String>['爱情', r'爱情|恋|婚|情深|告白'],
    <String>['友情', r'友情|兄弟|伙伴|团队|战友'],
    <String>['生存', r'生存|末日|灾难|逃杀|求生|废土'],
    <String>['冒险', r'冒险|探险|寻宝|秘境|旅'],
    <String>['救赎', r'救赎|原谅|和解|赎罪'],
    <String>['探索', r'探索|真相|秘密|谜|调查|考古'],
    <String>['知识', r'通识|入门|科普|教程|原理|指南'],
  ],
};

const Map<String, int> maxPerDim = <String, int>{
  'genre': 2, 'theme': 2, 'tone': 1, 'pace': 1, 'era': 1, 'audience': 1,
};
const int defaultPerDim = 1;

const Map<String, String> categoryToGenre = <String, String>{
  '男频网文': '玄幻',
  '无限流惊悚': '游戏',
  '悬疑盗墓推理': '悬疑',
  '心理学自助': '心理',
  '历史社科': '历史',
  '经典文学': '文学',
  '科幻': '科幻',
  '商业财会': '商业',
  '学习考证': '学习',
  '其他': '',
};

const Map<String, String> categoryToAudience = <String, String>{
  '男频网文': '男频',
  '无限流惊悚': '男频',
  '悬疑盗墓推理': '大众',
  '心理学自助': '心理',
  '历史社科': '大众',
  '经典文学': '大众',
  '科幻': '大众',
  '商业财会': '大众',
  '学习考证': '大众',
  '其他': '大众',
};

const Map<String, String> genreEra = <String, String>{
  '玄幻': '架空', '仙侠': '架空', '武侠': '古代', '历史': '古代',
  '科幻': '未来', '游戏': '架空', '军事': '现代', '都市': '现代',
  '心理': '现代', '商业': '现代', '学习': '现代', '文学': '现代',
  '纪实': '现代', '言情': '现代', '悬疑': '现代', '推理': '现代',
};
const Map<String, String> genreTone = <String, String>{
  '玄幻': '热血', '仙侠': '热血', '武侠': '热血', '军事': '热血',
  '游戏': '热血', '悬疑': '冷峻', '推理': '冷峻', '恐怖': '黑暗',
  '文学': '沉重', '纪实': '理性', '心理': '理性', '商业': '理性',
  '学习': '理性', '历史': '沉重', '科幻': '冷峻',
};
final RegExp nonFictionHint = RegExp(r'心理|自助|商业|经济|管理|会计|考试|教程|通识|科普|历史');

final Map<String, List<RegExp>> _dimRegex = <String, List<RegExp>>{
  for (final MapEntry<String, List<List<String>>> entry in dimensionRules.entries)
    entry.key: entry.value.map((List<String> pair) => RegExp(pair[1], caseSensitive: false)).toList(),
};

final Map<String, List<TagWeight>> _tagCache = <String, List<TagWeight>>{};

List<TagWeight> tagBook(String? rawTitle, {String author = '', String category = '', String note = ''}) {
  final String title = cleanText(rawTitle);
  if (title.isEmpty) return const <TagWeight>[];
  final String cat0 = category.isEmpty ? primaryCategory(title) : category;
  final String cacheKey = '$title|$author|$cat0|$note';
  final List<TagWeight>? cached = _tagCache[cacheKey];
  if (cached != null) return cached;

  final String text = '$title ${cleanText(author)} ${cleanText(note)}';
  final List<TagWeight> tags = <TagWeight>[];
  final Set<String> seen = <String>{};

  for (final String dimension in dimensionRules.keys) {
    final List<RegExp> regexes = _dimRegex[dimension]!;
    final int limit = maxPerDim[dimension] ?? defaultPerDim;
    final List<String> hits = <String>[];
    final List<List<String>> pairs = dimensionRules[dimension]!;
    for (int i = 0; i < pairs.length; i++) {
      final String tag = pairs[i][0];
      if (hits.contains(tag)) continue;
      if (regexes[i].hasMatch(text)) {
        hits.add(tag);
        if (hits.length >= limit) break;
      }
    }
    for (int index = 0; index < hits.length; index++) {
      final String tag = hits[index];
      final String key = '$dimension:$tag';
      if (seen.contains(key)) continue;
      seen.add(key);
      tags.add(TagWeight(dimension, tag, index == 0 ? 1.0 : 0.6));
    }
  }

  if (!tags.any((TagWeight t) => t.dim == 'genre')) {
    final String genre = categoryToGenre[cat0] ?? '';
    if (genre.isNotEmpty) {
      tags.add(TagWeight('genre', genre, 1.0));
      seen.add('genre:$genre');
    }
  }

  if (nonFictionHint.hasMatch(text)) {
    if (!tags.any((TagWeight t) => t.dim == 'tone')) {
      tags.add(const TagWeight('tone', '理性', 1.0));
    }
    if (!tags.any((TagWeight t) => t.dim == 'theme')) {
      tags.add(const TagWeight('theme', '知识', 0.8));
    }
  }

  if (!tags.any((TagWeight t) => t.dim == 'audience')) {
    final String audience = categoryToAudience[cat0] ?? '大众';
    if (audience.isNotEmpty) {
      tags.add(TagWeight('audience', audience, 0.7));
      seen.add('audience:$audience');
    }
  }

  final String mainGenre = tags.where((TagWeight t) => t.dim == 'genre').map((TagWeight t) => t.tag).firstOrNull ?? '';
  final List<TagWeight> fallbacks = <TagWeight>[
    TagWeight('era', genreEra[mainGenre] ?? '现代', 0.4),
    TagWeight('tone', genreTone[mainGenre] ?? '理性', 0.4),
    const TagWeight('pace', '慢热', 0.35),
    const TagWeight('theme', '探索', 0.35),
  ];
  for (final TagWeight fb in fallbacks) {
    if (tags.length >= 5) break;
    if (tags.any((TagWeight t) => t.dim == fb.dim)) continue;
    if (seen.contains(fb.key)) continue;
    seen.add(fb.key);
    tags.add(fb);
  }

  final List<TagWeight> result = tags.length > 10 ? tags.sublist(0, 10) : tags;
  if (_tagCache.length > 4096) _tagCache.clear();
  _tagCache[cacheKey] = result;
  return result;
}

List<String> tagKeys(String title, {String author = '', String category = ''}) {
  return tagBook(title, author: author, category: category).map((TagWeight t) => t.key).toList(growable: false);
}
