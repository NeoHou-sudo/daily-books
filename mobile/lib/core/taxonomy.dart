/// 分类规则与标题归一化（Python 版 `services/taxonomy.py` 的纯 Dart 移植）。
///
/// 全部是纯函数、零依赖、零网络，可在 Android 本机直接运行。
library;

import 'dart:math' as math;

class Rule {
  const Rule(this.name, this.pattern);
  final String name;
  final String pattern;
}

final List<Rule> rules = <Rule>[
  Rule('成人向加料', r'加料|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|乱伦'),
  Rule('无限流惊悚', r'无限恐怖|惊悚乐园|十日终焉|女寝大逃亡|废土世界|赛博游戏|王牌进化|无限流|无限游戏|无限列车|梦魇直播|饥饿学院|地球上线|万有引力|逃生|无限公路'),
  Rule('男频网文', r'斗破|完美世界|诡秘|宿命之环|高武|雪中悍刀行|剑来|大奉|道诡异仙|神秘复苏|我真是大明星|极品家丁|赘婿|回到明朝当王爷|始皇家的好圣孙|大秦|官道之色戒|权财|极品公子|超神机械师|星战|机动风暴|界王|进化危机|重生|重活了|斩神|官场|玄幻|仙侠|武侠'),
  Rule('悬疑盗墓推理', r'盗墓笔记|鬼吹灯|藏海花|沙海|极海听雷|法医秦明|白夜行|东野圭吾|沉默的巡游|怨气撞铃|七根凶简|半妖司藤|司藤|阿加莎|福尔摩斯|狄仁杰|悬疑|推理|同名同姓受害者协会|长长的回廊'),
  Rule('心理学自助', r'心理学|微反应|微表情|自控力|蛤蟆先生|被讨厌的勇气|怀斯曼|乌合之众|底层逻辑|你当像鸟|思考，快与慢|影响力|自我|焦虑|情绪|治愈|心理'),
  Rule('历史社科', r'历史|秦汉|王朝|帝国|地中海|佩拉宫|春之祭|劳伦斯|人类简史|全球通史|万历十五年|曾国藩|毛泽东|毛选|资本论|传统文化|中国文化|萨申卡|人类|文明|政治'),
  Rule('科幻', r'三体|沙丘|科幻'),
  Rule('经典文学', r'小王子|围城|红楼梦|百年孤独|余华|莫言|繁花|平凡的世界|窄门|金瓶梅|世界文学|村上春树|文学|龙族|哈利波特|甄嬛|马伯庸|长安的荔枝|Mango|小屁孩|金庸|鲁迅|沈从文|老舍|张爱玲|贾平凹|路遥|刘慈欣'),
  Rule('商业财会', r'会计|MBA|市场营销|管理|商业|财务|经济|富爸爸|会计准则|经营管理|管理学'),
  Rule('学习考证', r'俄语|网络工程师|初中|题库|教程|注册会计师|考试|词汇'),
];

final List<RegExp> _ruleRegex = rules.map((Rule r) => RegExp(r.pattern, caseSensitive: false)).toList();

final Set<String> hiddenCategories = <String>{'成人向加料'};

final RegExp adultWords = RegExp(
  r'加料|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影随形|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|乱伦',
  caseSensitive: false,
);
final RegExp hotBanned = RegExp(
  r'杂志|周刊|半月刊|增刊|月刊|年鉴|资料|教材|习题|指南|入门|教程|手册|百科|词典|字典|'
  r'语法|速成|题集|题库|真题|模拟|词汇|讲义|大纲|写作|文秘|申论|面试|高考|中考|初中|'
  r'小学|高中|大学|教研|教学|备课|练习|试卷|同步|必修|选修|四级|六级|套装|全集|大全集|'
  r'合集|全\d+[册部卷种]|共\d+[册部卷种]|小说集|作品集|精选集|文集|读库|书系|丛书|期刊|'
  r'日报|专刊|精选|文史资料|目录|评论|系列|大全|三部曲|年鉴|文集|'
  r'大系|严选集|经典集|必读|选集|部装|\d+部装|译文版|人教版|教辅|习题集|'
  r'科幻世界|读库|知音|故事会|意林|读者文摘|'
  r'\d+\s*[-–—~至]\s*\d+|'
  r'[一二三四五六七八九十]+至[一二三四五六七八九十\d]+[卷册部]',
  caseSensitive: false,
);
final RegExp bigBox = RegExp(r'大全集|全\d+[册部卷种]|共\d+[册部卷种]|套装共|全\d+部', caseSensitive: false);
final RegExp baitTitle = RegExp(r'充满诱惑|无敌|神级|必看|震惊|爽文|超级爽|逆天|开挂', caseSensitive: false);
final RegExp narrativeMarkers = RegExp(r'同学|少女|学妹|学姐|殿下|大人|公主|君|酱|恋爱|男友|女友|夫君|娘子|侯爷|王爷|江湖');

final Set<String> narrativeSensitive = <String>{'学习考证', '商业财会'};

const Map<String, String> familyOfCategory = <String, String>{
  '男频网文': 'webnovel',
  '无限流惊悚': 'webnovel',
  '成人向加料': 'webnovel',
  '悬疑盗墓推理': 'suspense',
  '心理学自助': 'psychology',
  '历史社科': 'history',
  '经典文学': 'literature',
  '科幻': 'scifi',
  '商业财会': 'business',
  '学习考证': 'learning',
};

const Map<String, double> interestWeights = <String, double>{
  'webnovel': 0.46,
  'suspense': 0.14,
  'psychology': 0.13,
  'history': 0.12,
  'literature': 0.11,
  'business': 0.05,
  'learning': 0.06,
  'scifi': 0.04,
};

const List<String> familyOrder = <String>[
  'webnovel', 'suspense', 'psychology', 'history',
  'literature', 'learning', 'business', 'scifi',
];

const List<String> hotQueries = <String>['玄幻', '无限流', '悬疑', '官场', '历史', '商业'];

const Map<String, Set<String>> hotAllowed = <String, Set<String>>{
  '玄幻': <String>{'男频网文'},
  '无限流': <String>{'无限流惊悚'},
  '悬疑': <String>{'悬疑盗墓推理'},
  '官场': <String>{'男频网文'},
  '历史': <String>{'历史社科'},
  '商业': <String>{'商业财会'},
};

const Map<String, Set<String>> hotRelaxed = <String, Set<String>>{
  '仙侠': <String>{'男频网文', '经典文学'},
  '都市': <String>{'男频网文'},
  '武侠': <String>{'男频网文', '经典文学'},
  '推理': <String>{'悬疑盗墓推理'},
  '心理学': <String>{'心理学自助'},
  '文学': <String>{'经典文学'},
  '科幻': <String>{'科幻'},
  '会计': <String>{'商业财会'},
  '俄语': <String>{'学习考证'},
  '重生': <String>{'男频网文'},
};

const Map<String, String> authorHints = <String, String>{
  '剑来': '烽火戏诸侯',
  '我在无限游戏里封神': '壶鱼辣椒',
  '万有引力': '骑鲸南去',
  '欢迎进入梦魇直播间': '桑沃',
  '最后的狄仁杰': '唐隐',
  '长长的回廊': '东野圭吾',
  '侯卫东官场笔记': '小桥老树',
  '认识商业': '威廉·尼克尔斯',
  '历史的荣耀': '张明扬',
};

const Map<String, String> doubanFamily = <String, String>{
  '心理学': 'psychology',
  '历史': 'history',
  '中国史': 'history',
  '历史文化': 'history',
  '社会纪实': 'history',
  '小说': 'literature',
  '文学': 'literature',
  '推理': 'suspense',
  '悬疑': 'suspense',
  '商业': 'business',
  '经济': 'business',
  '传记': 'history',
};

const Map<String, String> familyToCategory = <String, String>{
  'webnovel': '男频网文',
  'suspense': '悬疑盗墓推理',
  'psychology': '心理学自助',
  'history': '历史社科',
  'literature': '经典文学',
  'business': '商业财会',
  'scifi': '科幻',
  'learning': '学习考证',
};

const List<String> editions = <String>[
  '出版精校版', '校对版全本', '珍藏八改版', '精校版', '校对版', '全本', '全集',
  '套装', '番外', '最新版', '完结', '修订版', '新版', '珍藏版', '典藏版', '纪念版',
  '精装版', '平装版',
];
const Set<String> collectionAuthors = <String>{'余华', '东野圭吾', '莫言', '马伯庸', '法医秦明'};

final double maxWeight = interestWeights.values.reduce(math.max);

String cleanText(Object? text) {
  return (text ?? '').toString().trim().replaceAll(RegExp(r'\s+'), ' ');
}

String primaryCategory(String? raw) {
  final String text = raw ?? '';
  for (int i = 0; i < rules.length; i++) {
    if (!_ruleRegex[i].hasMatch(text)) continue;
    final String name = rules[i].name;
    if (narrativeSensitive.contains(name) && narrativeMarkers.hasMatch(text)) continue;
    return name;
  }
  return '其他';
}

String familyOf(String? category) => familyOfCategory[category] ?? 'other';

String displayTitle(String? raw) {
  String text = cleanText(raw);
  text = text.split(RegExp(r'[（(]')).first.trim();
  text = text.split(RegExp(r'\s+=\s+|\s+:\s+')).first.trim();
  return text.isEmpty ? cleanText(raw) : text;
}

String categoryTitle(String? raw) {
  String text = cleanText(raw);
  text = text.split(RegExp(r'[（(【\[]')).first;
  text = text.split(RegExp(r'\s*[:：—–]\s*')).first;
  return text.trim().isEmpty ? cleanText(raw) : text.trim();
}

String coreKey(String? raw) {
  String text = (raw ?? '').toString();
  text = text.replaceAll(RegExp(r'[（(【\[].*?[）)】\]]'), '');
  text = text.replaceAll(RegExp(r'\d+\s*[-~–—至到]\s*\d+'), '');
  text = text.split(RegExp(r'\s+=\s+|\s*[:：]\s*')).first;
  text = text.replaceAll(RegExp(r'''[\s\-_—–·•:：,，.。!！?？'"“”《》/\\|]+'''), '').toLowerCase();
  final List<String> sortedEditions = List<String>.of(editions)..sort((String a, String b) => b.length.compareTo(a.length));
  for (final String word in sortedEditions) {
    text = text.replaceAll(word.toLowerCase(), '');
  }
  text = text.replaceAll(RegExp(r'第[一二三四五六七八九十百零两0-9]+[卷册部集]'), '');
  return text;
}

String cleanAuthor(Object? author) {
  String text = cleanText(author);
  text = text.replaceAll(RegExp(r'\[.*?\]'), '').trim();
  text = text.split(';').first.trim();
  return text.length > 60 ? text.substring(0, 60) : text;
}

/// 作者匹配用的键（v3.8 AC4）：去国籍括号、只取第一位作者、去空白与标点、转小写。
/// 与 Rust 侧 `taxonomy::author_key` 同口径。
String authorKey(Object? author) {
  String text = cleanAuthor(author);
  text = text.replaceAll(RegExp(r'[（(【〔\[][^）)】〕\]]{1,8}[）)】〕\]]'), '');
  final String first = text
      .split(RegExp(r'[/、,，;；&和]'))
      .first
      .trim();
  return first
      .toLowerCase()
      .replaceAll(RegExp(r'[^a-z0-9\u4e00-\u9fff]'), '');
}

/// 两个作者名是不是同一个人（书名相同、作者不同时用来区分，v3.8 AC4）。
/// 与 Rust 侧 `taxonomy::authors_match` 同口径。
bool authorsMatch(Object? a, Object? b) {
  final String ka = authorKey(a);
  final String kb = authorKey(b);
  if (ka.isEmpty || kb.isEmpty) return false;
  if (ka == kb) return true;
  if (ka.length >= 2 && kb.length >= 2 && (ka.contains(kb) || kb.contains(ka))) {
    return true;
  }
  final Set<String> wa = _authorWords(a);
  final Set<String> wb = _authorWords(b);
  return wa.length >= 2 && wa.length == wb.length && wa.containsAll(wb);
}

Set<String> _authorWords(Object? author) {
  String text = cleanAuthor(author).toLowerCase();
  text = text.replaceAll(RegExp(r'[（(【〔\[][^）)】〕\]]{1,8}[）)】〕\]]'), '');
  final String first = text.split(RegExp(r'[/、,，;；&和]')).first;
  return first
      .split(RegExp(r'[^a-z0-9\u4e00-\u9fff]+'))
      .where((String w) => w.isNotEmpty)
      .toSet();
}

bool isExplicitAdult(String? title) => adultWords.hasMatch(title ?? '');

double familyWeight(String? category) {
  return (interestWeights[familyOf(category)] ?? 0.02) / maxWeight;
}

int compareFamilyOrOther(String a, String b) => familyOrder.indexOf(a).compareTo(familyOrder.indexOf(b));
