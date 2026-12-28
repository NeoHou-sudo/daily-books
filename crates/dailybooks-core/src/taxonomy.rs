//! 分类规则与标题归一化（`backend/app/services/taxonomy.py` 的纯 Rust 移植）。
//!
//! 书单推荐与线上书库目录共用：10 条分类规则（先命中先归类）、偏好家族与权重、
//! 热门搜索白名单、作者提示、豆瓣映射、标题/作者清理。全部是纯函数，
//! 不碰数据库也不发网络请求。正则一律用 `LazyLock` 缓存，`re.I` 规则用
//! `RegexBuilder::case_insensitive(true)`。

use regex::{Regex, RegexBuilder};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

// ------------------------------------------------------------------ 分类规则

/// 线上书库 / Z-Recommend / Z-Library 热门搜索共用；顺序即优先级（先命中先归类）。
/// 与 Python `taxonomy.RULES` 逐条一致，匹配时大小写不敏感（对应 `re.I`）。
pub const RULES: &[(&str, &str)] = &[
    (
        "成人向加料",
        r"加料|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|乱伦",
    ),
    (
        "无限流惊悚",
        r"无限恐怖|惊悚乐园|十日终焉|女寝大逃亡|废土世界|赛博游戏|王牌进化|无限流|无限游戏|无限列车|梦魇直播|饥饿学院|地球上线|万有引力|逃生|无限公路",
    ),
    (
        "男频网文",
        r"神墓|辰东|遮天|吞噬星空|我天命大反派|天命大反派|凡人修仙|斗罗大陆|武动乾坤|大主宰|圣墟|仙逆|求魔|唐家三少|天蚕土豆|我吃西红柿|诸天|万界|系统流|无敌流|洪荒|修真|网游|电竞|签到|斗破|完美世界|诡秘|宿命之环|高武|雪中悍刀行|剑来|大奉|道诡异仙|神秘复苏|我真是大明星|极品家丁|赘婿|回到明朝当王爷|始皇家的好圣孙|大秦|官道之色戒|权财|极品公子|超神机械师|星战|机动风暴|界王|进化危机|重生|重活了|斩神|官场|玄幻|仙侠|武侠",
    ),
    (
        "悬疑盗墓推理",
        r"盗墓笔记|鬼吹灯|藏海花|沙海|极海听雷|法医秦明|白夜行|东野圭吾|沉默的巡游|怨气撞铃|七根凶简|半妖司藤|司藤|阿加莎|福尔摩斯|狄仁杰|悬疑|推理|同名同姓受害者协会|长长的回廊",
    ),
    (
        "心理学自助",
        r"心理学|微反应|微表情|自控力|蛤蟆先生|被讨厌的勇气|怀斯曼|乌合之众|底层逻辑|你当像鸟|思考，快与慢|影响力|自我|焦虑|情绪|治愈|心理",
    ),
    (
        "历史社科",
        r"历史|秦汉|王朝|帝国|地中海|佩拉宫|春之祭|劳伦斯|人类简史|全球通史|万历十五年|曾国藩|毛泽东|毛选|资本论|传统文化|中国文化|萨申卡|人类|文明|政治",
    ),
    ("科幻", r"三体|沙丘|科幻"),
    (
        "诗歌散文",
        r"诗歌|诗集|散文|随笔|飞鸟集|泰戈尔|海子|面朝大海|北岛|顾城|席慕蓉|余光中|里尔克|聂鲁达",
    ),
    (
        "经典文学",
        r"小王子|围城|红楼梦|百年孤独|余华|莫言|繁花|平凡的世界|窄门|金瓶梅|世界文学|村上春树|文学|龙族|哈利波特|甄嬛|马伯庸|长安的荔枝|Mango|小屁孩|金庸|鲁迅|沈从文|老舍|张爱玲|贾平凹|路遥|刘慈欣",
    ),
    (
        "商业财会",
        r"会计|MBA|市场营销|管理|商业|财务|经济|富爸爸|会计准则|经营管理|管理学",
    ),
    (
        "学习考证",
        r"俄语|网络工程师|初中|题库|教程|注册会计师|考试|词汇",
    ),
];

/// 公开输出（标签、画像、书单）里需要隐藏的类别。
pub const HIDDEN_CATEGORIES: &[&str] = &["成人向加料"];

/// 标题里的（略）用词：任何候选先过滤一遍（Python 未加 `re.I`，保持大小写敏感）。
pub static ADULT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"（略）|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP")
        .expect("ADULT_WORDS 正则无法编译")
});

/// 英文成人词：整词匹配、忽略大小写。词表保持保守，避免误伤正常书名/作者。
pub static ADULT_WORDS_EN: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"\b(erotica|erotic|nsfw|porn|pornographic|hentai|bdsm|xxx|smut|sexual)\b")
        .case_insensitive(true)
        .build()
        .expect("ADULT_WORDS_EN 正则无法编译")
});

/// 中文成人词（不含英文），用于展示给用户看判定口径。
pub const ADULT_WORDS_CN_TEXT: &[&str] = &[
    "（略）",
    "绿帽",
    "调教",
    "淫",
    "偷香",
    "艳情",
    "欲望传说",
    "女神攻略",
    "出卖女神",
    "如影逐形",
    "性能力",
    "八改版",
    "九流术士",
    "娱乐春秋",
    "邪门歪道系统",
    "色无戒",
    "情妇",
    "高H",
    "NP",
];

/// 英文成人词（展示用）。
pub const ADULT_WORDS_EN_TEXT: &[&str] = &[
    "erotica",
    "erotic",
    "nsfw",
    "porn",
    "pornographic",
    "hentai",
    "bdsm",
    "xxx",
    "smut",
    "sexual",
];

/// 杂志/教材/合订本等不适合放进每日书单的极端词。
pub static HOT_BANNED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"杂志|周刊|半月刊|增刊|月刊|年鉴|资料|教材|习题|指南|入门|教程|手册|百科|词典|字典|",
        r"语法|速成|题集|题库|真题|模拟|词汇|讲义|大纲|写作|文秘|申论|面试|高考|中考|初中|",
        r"小学|高中|大学|教研|教学|备课|练习|试卷|同步|必修|选修|四级|六级|套装|全集|大全集|",
        r"合集|全\d+[册部卷种]|共\d+[册部卷种]|小说集|作品集|精选集|文集|读库|书系|丛书|期刊|",
        r"日报|专刊|精选|文史资料|目录|评论|系列|大全|三部曲|年鉴|文集|",
        // 实测从 Z-Library 热门搜索里混进来的低质类型：合集/大系/套装/教材/杂志副刊
        r"大系|严选集|经典集|必读|选集|部装|\d+部装|译文版|人教版|教辅|习题集|",
        r"科幻世界|读库|知音|故事会|意林|读者文摘|",
        // 卷数范围：镖人1-10；一至七卷
        r"\d+\s*[-–—~至]\s*\d+|",
        r"[一二三四五六七八九十]+至[一二三四五六七八九十\d]+[卷册部]"
    ))
    .expect("HOT_BANNED 正则无法编译")
});

/// Z-Recommend 中动辄几十册的大部头，日常阅读门槛高，先从简。
pub static BIG_BOX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"大全集|全\d+[册部卷种]|共\d+[册部卷种]|套装共|全\d+部")
        .expect("BIG_BOX 正则无法编译")
});

/// 标题党痕迹：拼凑的网文或成功学。
pub static BAIT_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"充满诱惑|无敌|神级|必看|震惊|爽文|超级爽|逆天|开挂")
        .expect("BAIT_TITLE 正则无法编译")
});

// ------------------------------------------------------------------ 家族与权重

/// 分类 -> 偏好家族（用于打分加权，也用于豆瓣分类映射）。
pub const FAMILY_OF_CATEGORY: &[(&str, &str)] = &[
    ("男频网文", "webnovel"),
    ("无限流惊悚", "webnovel"),
    ("成人向加料", "webnovel"),
    ("悬疑盗墓推理", "suspense"),
    ("心理学自助", "psychology"),
    ("历史社科", "history"),
    ("经典文学", "literature"),
    ("诗歌散文", "literature"),
    ("科幻", "scifi"),
    ("商业财会", "business"),
    ("学习考证", "learning"),
];

/// 偏好家族展示/分配顺序。
pub const FAMILY_ORDER: &[&str] = &[
    "webnovel",
    "suspense",
    "psychology",
    "history",
    "literature",
    "learning",
    "business",
    "scifi",
];

/// 书库实际占比 + Z-Recommend 里大量盗墓/悬疑带来的上调。
pub const INTEREST_WEIGHTS: &[(&str, f64)] = &[
    ("webnovel", 0.46),
    ("suspense", 0.14),
    ("psychology", 0.13),
    ("history", 0.12),
    ("literature", 0.11),
    ("business", 0.05),
    ("learning", 0.06),
    ("scifi", 0.04),
];

/// 权重最大值（`INTEREST_WEIGHTS` 中的最大项）。
pub const MAX_WEIGHT: f64 = 0.46;

/// 线上书库热门搜索词；白名单把每个词限制在它真正对应的分类里。
pub const HOT_QUERIES: &[&str] = &["玄幻", "无限流", "悬疑", "官场", "历史", "商业"];

/// 「全本 / 全集」栏目用的搜索词（v3.5 AC2）。
///
/// Z-Library 没有「完本」概念，这四个中文词 + 年份筛选是最接近的替代。
pub const COMPLETE_QUERIES: &[&str] = &["全本", "全集", "套装", "完结"];

/// 「全本」栏目预热时用的起始年份（实测 `yearFrom=2010` 能把 102 条压到 34 条）。
pub const COMPLETE_YEAR_FROM: &str = "2010";

/// 热门搜索词 -> 允许的分类（严格白名单）。
pub const HOT_ALLOWED: &[(&str, &[&str])] = &[
    ("玄幻", &["男频网文"]),
    ("无限流", &["无限流惊悚"]),
    ("悬疑", &["悬疑盗墓推理"]),
    ("官场", &["男频网文"]),
    ("历史", &["历史社科"]),
    ("商业", &["商业财会"]),
];

/// 这些搜索词按优先级过滤，但允许落入的类别比 `HOT_ALLOWED` 更宽。
pub const HOT_RELAXED: &[(&str, &[&str])] = &[
    ("仙侠", &["男频网文", "经典文学"]),
    ("都市", &["男频网文"]),
    ("武侠", &["男频网文", "经典文学"]),
    ("推理", &["悬疑盗墓推理"]),
    ("心理学", &["心理学自助"]),
    ("文学", &["经典文学"]),
    ("科幻", &["科幻"]),
    ("会计", &["商业财会"]),
    ("俄语", &["学习考证"]),
    ("重生", &["男频网文"]),
];

/// 快照里作者字段为空时的人工补充（书单里作者列不该留空）。
pub const AUTHOR_HINTS: &[(&str, &str)] = &[
    ("剑来", "烽火戏诸侯"),
    ("我在无限游戏里封神", "壶鱼辣椒"),
    ("万有引力", "骑鲸南去"),
    ("欢迎进入梦魇直播间", "桑沃"),
    ("最后的狄仁杰", "唐隐"),
    ("长长的回廊", "东野圭吾"),
    ("侯卫东官场笔记", "小桥老树"),
    ("认识商业", "威廉·尼克尔斯"),
    ("历史的荣耀", "张明扬"),
];

/// 豆瓣标签/栏目 -> 偏好家族。
pub const DOUBAN_FAMILY: &[(&str, &str)] = &[
    ("心理学", "psychology"),
    ("历史", "history"),
    ("中国史", "history"),
    ("历史文化", "history"),
    ("社会纪实", "history"),
    ("小说", "literature"),
    ("文学", "literature"),
    ("推理", "suspense"),
    ("悬疑", "suspense"),
    ("商业", "business"),
    ("经济", "business"),
    ("传记", "history"),
];

/// 偏好家族 -> 分类。
pub const FAMILY_TO_CATEGORY: &[(&str, &str)] = &[
    ("webnovel", "男频网文"),
    ("suspense", "悬疑盗墓推理"),
    ("psychology", "心理学自助"),
    ("history", "历史社科"),
    ("literature", "经典文学"),
    ("business", "商业财会"),
    ("scifi", "科幻"),
    ("learning", "学习考证"),
];

/// 标题里的版本/形态词（按 Python 原顺序；使用时按长度倒序删除）。
pub const EDITIONS: &[&str] = &[
    "出版精校版",
    "校对版全本",
    "珍藏八改版",
    "精校版",
    "校对版",
    "全本",
    "全集",
    "套装",
    "番外",
    "最新版",
    "完结",
    "修订版",
    "新版",
    "珍藏版",
    "典藏版",
    "纪念版",
    "精装版",
    "平装版",
];

/// 合集型作者：热门搜索里这些作者多半是几十册合集，先避开。
pub const COLLECTION_AUTHORS: &[&str] = &["余华", "东野圭吾", "莫言", "马伯庸", "法医秦明"];

/// 豆瓣候选最低评分。
pub const DOUBAN_MIN_RATING: f64 = 8.0;
/// 豆瓣候选最低评价人数。
pub const DOUBAN_MIN_VOTES: u64 = 200;

// ------------------------------------------------------------------ 叙事防误判

/// 叙事类标记：带这些词的书是小说/轻小说，不是「学习考证」或「商业财会」，
/// 否则《邻座的艾琳同学偶尔会用俄语悄悄撒娇》会因为「俄语」被归成考证书。
pub static NARRATIVE_MARKERS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"同学|少女|学妹|学姐|殿下|大人|公主|君|酱|恋爱|男友|女友|夫君|娘子|侯爷|王爷|江湖")
        .expect("NARRATIVE_MARKERS 正则无法编译")
});

/// 这两类误判代价最高：一本小说混进「学习考证」比漏一本难看得多。
pub const NARRATIVE_SENSITIVE: &[&str] = &["学习考证", "商业财会"];

// ------------------------------------------------------------------ 缓存正则

/// 10 条分类规则编译后的正则（大小写不敏感，对应 Python 的 `re.I`）。
static COMPILED_RULES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    RULES
        .iter()
        .map(|(name, pattern)| {
            let regex = RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .unwrap_or_else(|e| panic!("分类规则「{name}」正则无法编译: {e}"));
            (*name, regex)
        })
        .collect()
});

/// `display_title`：按 `\s+=\s+|\s+:\s+` 取第一段。
static TITLE_SEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+=\s+|\s+:\s+").expect("TITLE_SEP 正则无法编译"));

/// `category_title`：按冒号/破折号取主名。
static CATEGORY_SEP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s*[:：—–]\s*").expect("CATEGORY_SEP 正则无法编译"));

/// `core_key` 第一步：去掉成对括号（含其中内容）。
static CORE_BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[（(【\[].*?[）)】\]]").expect("CORE_BRACKETS 正则无法编译"));
/// `core_key` 第二步：去掉卷数范围，如 `1-10`、`1至3`。
static CORE_RANGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\d+\s*[-~–—至到]\s*\d+").expect("CORE_RANGE 正则无法编译"));
/// `core_key` 第三步：按 ` = ` / 冒号切首段。
static CORE_SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+=\s+|\s*[:：]\s*").expect("CORE_SPLIT 正则无法编译"));
/// `core_key` 第四步：去标点/空白。
static CORE_PUNCT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"[\s\-_—–·•:：,，.。!！?？'"“”《》/\\|]+"#).expect("CORE_PUNCT 正则无法编译")
});
/// `core_key` 最后一步：去 `第X卷/册/部/集`。
static CORE_VOLUME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"第[一二三四五六七八九十百零两0-9]+[卷册部集]").expect("CORE_VOLUME 正则无法编译")
});

/// `clean_author`：去掉方括号补充。
static AUTHOR_BRACKETS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[.*?\]").expect("AUTHOR_BRACKETS 正则无法编译"));

/// `year_of`：匹配第一个四位年份。
static YEAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:19|20)\d{2}").expect("YEAR_RE 正则无法编译"));

/// `EDITIONS` 按长度倒序（同长度保持原顺序，与 Python `sorted(..., key=len, reverse=True)` 一致）。
static SORTED_EDITIONS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut words: Vec<&str> = EDITIONS.to_vec();
    words.sort_by_key(|w| std::cmp::Reverse(w.chars().count()));
    words.into_iter().map(|w| w.to_lowercase()).collect()
});

// ------------------------------------------------------------------ 文本工具

/// 压平空白，转字符串（连续 Unicode 空白压成一个半角空格并 trim）。
pub fn clean_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn table_lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table.iter().find_map(|&(k, v)| (k == key).then_some(v))
}

fn hot_table_lookup(
    table: &'static [(&'static str, &'static [&'static str])],
    key: &str,
) -> Option<&'static [&'static str]> {
    table.iter().find_map(|&(k, v)| (k == key).then_some(v))
}

/// 按 RULES 顺序返回第一个命中的分类；都不命中返回「其他」。
///
/// 命中「学习考证」「商业财会」且 `NARRATIVE_MARKERS` 命中时跳过该条继续匹配
/// 后面的规则（Python 的 `continue`），避免轻小说因「俄语」「商业」被误判。
pub fn primary_category(text: &str) -> String {
    for (name, regex) in COMPILED_RULES.iter() {
        if !regex.is_match(text) {
            continue;
        }
        // 小说/轻小说不该被归到「学习考证」「商业财会」
        if NARRATIVE_SENSITIVE.contains(name) && NARRATIVE_MARKERS.is_match(text) {
            continue;
        }
        return (*name).to_string();
    }
    "其他".to_string()
}

/// 分类 -> 偏好家族；未知分类归 other。
pub fn family_of(category: &str) -> String {
    table_lookup(FAMILY_OF_CATEGORY, category)
        .unwrap_or("other")
        .to_string()
}

/// 偏好家族 -> 分类；未知家族归「其他」。
pub fn family_to_category(family: &str) -> &'static str {
    table_lookup(FAMILY_TO_CATEGORY, family).unwrap_or("其他")
}

/// 去掉电商式括号卖点与 ` = ` / ` : ` 后缀，只保留书名主体。
pub fn display_title(title: &str) -> String {
    let cleaned = clean_text(title);
    let head = match cleaned.find(['（', '(']) {
        Some(idx) => &cleaned[..idx],
        None => cleaned.as_str(),
    };
    let head = match TITLE_SEP.find(head) {
        Some(m) => &head[..m.start()],
        None => head,
    }
    .trim();
    if head.is_empty() {
        cleaned
    } else {
        head.to_string()
    }
}

/// 分类用的主标题。
///
/// `display_title()` 会保留副标题（「金瓶梅：崇祯本」要完整显示），但分类
/// 不能带副标题，否则「生命3.0：人工智能时代，人类的进化与重生」会因为
/// 副标题里的「重生」被误判成男频网文。这里只取冒号/破折号前的主名。
pub fn category_title(title: &str) -> String {
    let cleaned = clean_text(title);
    let head = match cleaned.find(['（', '(', '【', '[']) {
        Some(idx) => &cleaned[..idx],
        None => cleaned.as_str(),
    };
    let head = match CATEGORY_SEP.find(head) {
        Some(m) => &head[..m.start()],
        None => head,
    }
    .trim();
    if head.is_empty() {
        cleaned
    } else {
        head.to_string()
    }
}

/// 标题归一化，用于把不同版本/册数识别为同一本书。
///
/// 冒号（半角/全角）一律当分隔符切掉：《斗破苍穹：典藏版》与《斗破苍穹》同键。
pub fn core_key(title: &str) -> String {
    let mut text = title.to_string();
    text = CORE_BRACKETS.replace_all(&text, "").into_owned();
    text = CORE_RANGE.replace_all(&text, "").into_owned();
    let head = match CORE_SPLIT.find(&text) {
        Some(m) => &text[..m.start()],
        None => text.as_str(),
    };
    let mut key = CORE_PUNCT.replace_all(head, "").to_lowercase();
    for word in SORTED_EDITIONS.iter() {
        key = key.replace(word.as_str(), "");
    }
    CORE_VOLUME.replace_all(&key, "").into_owned()
}

/// 作者字段清理：去掉方括号补充、只取第一位、限长 60 个字符。
pub fn clean_author(author: &str) -> String {
    let text = clean_text(author);
    let text = AUTHOR_BRACKETS.replace_all(&text, "");
    let text = text.trim();
    let first = text.split(';').next().unwrap_or("").trim();
    first.chars().take(60).collect()
}

/// 国籍 / 译者之类的括号补充：`（英）`、`(美)`、`【日】`、`〔波〕`。
static AUTHOR_NATION_BRACKETS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[（(【〔\[][^）)】〕\]]{1,8}[）)】〕\]]").expect("AUTHOR_NATION_BRACKETS 正则无法编译")
});

/// 作者匹配用的键（v3.8 AC4）：去掉国籍括号、只取第一位作者、去空白与标点、转小写。
pub fn author_key(author: &str) -> String {
    let text = clean_author(author);
    let text = AUTHOR_NATION_BRACKETS.replace_all(&text, "");
    let first = text
        .split(|c: char| matches!(c, '/' | '、' | ',' | '，' | ';' | '；' | '&' | '和'))
        .next()
        .unwrap_or("")
        .trim();
    first
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 两个作者名是不是同一个人（书名相同、作者不同时用来区分，v3.8 AC4）。
///
/// 判据：规范化后的键相等、互相包含（「刘慈欣」vs「刘慈欣 著」）、
/// 或者拉丁名的词集合相同（「J.K. Rowling」vs「Rowling J.K.」）。
pub fn authors_match(a: &str, b: &str) -> bool {
    let ka = author_key(a);
    let kb = author_key(b);
    if ka.is_empty() || kb.is_empty() {
        return false;
    }
    if ka == kb {
        return true;
    }
    if ka.chars().count() >= 2 && kb.chars().count() >= 2 && (ka.contains(&kb) || kb.contains(&ka)) {
        return true;
    }
    let wa = author_words(a);
    let wb = author_words(b);
    wa.len() >= 2 && wa == wb
}

/// 按「词」拆的作者键（拉丁名用：「J.K. Rowling」和「Rowling J.K.」词集合相同）。
fn author_words(author: &str) -> std::collections::BTreeSet<String> {
    let text = clean_author(author);
    let text = AUTHOR_NATION_BRACKETS.replace_all(&text, "").to_lowercase();
    let first = text
        .split(|c: char| matches!(c, '/' | '、' | ',' | '，' | ';' | '；' | '&' | '和'))
        .next()
        .unwrap_or("");
    first
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_string())
        .collect()
}

/// 标题是否命中（略）用词（这类书不进书单、不进目录标签）。
pub fn is_explicit_adult(title: &str) -> bool {
    ADULT_WORDS.is_match(title)
}

/// 书名是否命中成人词表（中文词 + 英文整词）。只匹配书名，不匹配作者。
pub fn is_adult_title(title: &str) -> bool {
    is_explicit_adult(title) || ADULT_WORDS_EN.is_match(title)
}

/// 格式是否为 CBZ 漫画（用于「隐藏 CBZ 漫画」开关）。
pub fn is_cbz(extension: &str) -> bool {
    extension.trim().eq_ignore_ascii_case("cbz")
}

/// 偏好权重归一化到 0~1，用于打分。
pub fn family_weight(category: &str) -> f64 {
    let family = family_of(category);
    let weight = INTEREST_WEIGHTS
        .iter()
        .find_map(|&(name, value)| (name == family).then_some(value))
        .unwrap_or(0.02);
    weight / MAX_WEIGHT
}

/// 豆瓣标签/栏目 -> 分类；认不出来返回「其他」。
///
/// 栏目（`sections`）优先于标签（`tags`）；标签若带 `标签·` 前缀先剥掉。
pub fn category_from_tags(tags: &[String], sections: &[String]) -> String {
    for raw in sections.iter().chain(tags.iter()) {
        let key = raw.strip_prefix("标签·").unwrap_or(raw.as_str());
        if let Some(family) = table_lookup(DOUBAN_FAMILY, key) {
            return table_lookup(FAMILY_TO_CATEGORY, family)
                .unwrap_or("其他")
                .to_string();
        }
    }
    "其他".to_string()
}

/// 豆瓣条目分类：先看标签/栏目，再按标题+简介兜底。
pub fn douban_category(item: &crate::model::DoubanItem) -> String {
    let cat = category_from_tags(&item.tags, &item.sections);
    if cat != "其他" {
        return cat;
    }
    primary_category(&format!("{} {}", item.title, item.abstract_))
}

/// 从任意文本里抠出第一个四位年份（19xx / 20xx）；没有返回空串。
pub fn year_of(text: &str) -> String {
    YEAR_RE
        .find(text)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

/// 标题是否命中杂志/教材/合集等不适合进书单的极端词。
pub fn is_hot_banned(title: &str) -> bool {
    HOT_BANNED.is_match(title)
}

/// 标题是否是几十册的大部头合集。
pub fn is_big_box(title: &str) -> bool {
    BIG_BOX.is_match(title)
}

/// 标题是否有明显标题党痕迹。
pub fn is_bait_title(title: &str) -> bool {
    BAIT_TITLE.is_match(title)
}

/// 快照里作者为空时的人工补充。先按传入标题精确查，再用 `display_title` 归一后查。
pub fn author_hint(title: &str) -> Option<&'static str> {
    if let Some(hint) = table_lookup(AUTHOR_HINTS, title) {
        return Some(hint);
    }
    let shown = display_title(title);
    if shown != title {
        return table_lookup(AUTHOR_HINTS, &shown);
    }
    None
}

/// 生成热门搜索抓取计划：`(query, allowed_categories, label)`。
///
/// 先按 `HOT_QUERIES` 固定顺序（玄幻/无限流/悬疑/官场/历史/商业）处理快照里存在的词，
/// 再按快照键顺序补其余出现在 `HOT_RELAXED`（优先）或 `HOT_ALLOWED` 里的词；
/// `label` 与 `query` 相同（对齐 Python `recommender._iter_queries`）。
pub fn hot_query_plan(
    queries: &BTreeMap<String, Vec<Value>>,
) -> Vec<(String, Vec<String>, String)> {
    let to_vec = |items: &[&str]| items.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
    let mut plan: Vec<(String, Vec<String>, String)> = Vec::new();
    let mut used: BTreeSet<&str> = BTreeSet::new();

    for &query in HOT_QUERIES {
        if queries.contains_key(query) {
            let allowed = hot_table_lookup(HOT_ALLOWED, query).unwrap_or(&[]);
            plan.push((query.to_string(), to_vec(allowed), query.to_string()));
            used.insert(query);
        }
    }

    for query in queries.keys() {
        if used.contains(query.as_str()) {
            continue;
        }
        let allowed =
            hot_table_lookup(HOT_RELAXED, query).or_else(|| hot_table_lookup(HOT_ALLOWED, query));
        if let Some(allowed) = allowed {
            plan.push((query.clone(), to_vec(allowed), query.clone()));
        }
    }

    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DoubanItem;
    use serde_json::json;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_string()).collect()
    }

    // ---------------------------------------------------------- 旧测试基线

    #[test]
    fn primary_category_matches_known_titles() {
        assert_eq!(primary_category("诡秘之主"), "男频网文");
        assert_eq!(primary_category("盗墓笔记"), "悬疑盗墓推理");
        assert_eq!(primary_category("三体"), "科幻");
        assert_eq!(primary_category("蛤蟆先生去看心理医生"), "心理学自助");
        assert_eq!(primary_category("全球通史"), "历史社科");
        assert_eq!(primary_category("某个完全不认识的标题"), "其他");
        assert_eq!(primary_category(""), "其他");
    }

    /// v3.4 AC1：书库里的男频网文不能被判成「其他」而被推荐丢掉；诗歌也不该混进男频。
    #[test]
    fn male_orbweb_titles_and_poetry_are_classified() {
        for title in [
            "神墓",
            "遮天",
            "吞噬星空",
            "玄幻:我天命大反派",
            "凡人修仙传",
            "斗罗大陆",
            "武动乾坤",
            "大主宰",
            "圣墟",
            "仙逆",
            "求魔",
            "诸天万界之签到成仙",
            "系统流开局无敌",
            "洪荒之我是混沌",
            "网游之最强战神",
            "电竞之巅峰荣耀",
        ] {
            assert_eq!(
                primary_category(title),
                "男频网文",
                "书名「{title}」应归男频网文"
            );
        }
        for title in ["泰戈尔", "飞鸟集", "海子", "面朝大海", "北岛", "顾城", "席慕蓉", "散文精选"] {
            assert_eq!(primary_category(title), "诗歌散文", "书名「{title}」应归诗歌散文");
        }
        // 两类的家族不同：诗歌走 literature，男频走 webnovel
        assert_ne!(family_of(&primary_category("神墓")), family_of(&primary_category("飞鸟集")));
        assert_eq!(family_of("诗歌散文"), "literature");
        assert_eq!(family_of("男频网文"), "webnovel");
    }

    #[test]
    fn accounting_book_goes_to_business() {
        // 「会计」规则排在「学习考证」前面，会计类书目应归到商业财会
        assert_eq!(primary_category("注册会计师考试题库"), "商业财会");
    }

    #[test]
    fn science_fiction_classified_by_title_not_author() {
        // 分类只看书名：不能因为作者「刘慈欣」命中经典文学规则就把《三体》归错类
        assert_eq!(primary_category("三体"), "科幻");
        assert_eq!(primary_category("三体 刘慈欣"), "科幻");
        assert_eq!(primary_category("刘慈欣"), "经典文学");
    }

    #[test]
    fn core_key_normalises_editions() {
        assert_eq!(core_key("三体（全三册）"), core_key("三体"));
        assert_eq!(core_key("斗破苍穹：典藏版"), core_key("斗破苍穹"));
        assert_eq!(core_key(""), "");
    }

    #[test]
    fn core_key_distinguishes_different_books() {
        assert_eq!(core_key("三体"), "三体");
        assert_ne!(core_key("三体"), core_key("三体Ⅱ黑暗森林"));
    }

    #[test]
    fn authors_match_handles_nationality_and_aliases() {
        assert!(authors_match("刘慈欣", "刘慈欣 著"));
        assert!(authors_match("[波] 雷沙德·卡普希钦斯基", "雷沙德·卡普希钦斯基"));
        assert!(authors_match("（英）阿加莎·克里斯蒂", "阿加莎·克里斯蒂"));
        assert!(authors_match("J.K. Rowling", "Rowling J.K."));
        assert!(authors_match("阿加莎·克里斯蒂 阿加莎·克里斯蒂]", "阿加莎·克里斯蒂"));
        assert!(!authors_match("刘慈欣", "余华"));
        assert!(!authors_match("", "刘慈欣"));
        assert!(!authors_match("三体", ""));
    }

    #[test]
    fn display_title_strips_marketing_brackets() {
        assert_eq!(display_title("三体（典藏纪念版）"), "三体");
        assert_eq!(
            display_title("The Three-Body Problem = 三体"),
            "The Three-Body Problem"
        );
    }

    #[test]
    fn adult_words_flagged() {
        assert!(is_explicit_adult("（略）版斗破"));
        assert!(!is_explicit_adult("斗破苍穹"));
        assert!(is_explicit_adult("高H 合集"));
        assert!(is_explicit_adult("NP 文"));
        assert!(is_explicit_adult("绿帽系统"));
        assert!(is_explicit_adult("调教手册"));
        assert!(!is_explicit_adult(""));
    }

    #[test]
    fn hidden_categories_are_not_public() {
        assert!(HIDDEN_CATEGORIES.contains(&"成人向加料"));
        assert_eq!(HIDDEN_CATEGORIES.len(), 1);
    }

    // ---------------------------------------------------------- 叙事防误判

    #[test]
    fn narrative_markers_prevent_learning_misclassification() {
        // 轻小说里有「俄语」和「同学」，不能归成考证书
        assert_eq!(
            primary_category("邻座的艾琳同学偶尔会用俄语悄悄撒娇"),
            "其他"
        );
        // 没有叙事标记的俄语书仍归学习考证
        assert_eq!(primary_category("标准俄语"), "学习考证");
        assert_eq!(primary_category("俄语入门"), "学习考证");
    }

    #[test]
    fn narrative_markers_skip_sensitive_rule_and_continue() {
        // 商业财会（敏感）命中「商业」，但有「少女」→ 跳过；学习考证也没命中 → 其他
        assert_eq!(primary_category("商业笔记 少女"), "其他");
        // 学习考证（敏感）命中「俄语」「考试」，有「少女」→ 跳过 → 其他
        assert_eq!(primary_category("少女的俄语考试"), "其他");
        // 无叙事标记则正常归类
        assert_eq!(primary_category("商业管理"), "商业财会");
    }

    #[test]
    fn category_title_strips_subtitles_for_classification() {
        let raw = "生命3.0：人工智能时代，人类的进化与重生";
        // 原始标题会被副标题里的「重生」带成男频网文
        assert_eq!(primary_category(raw), "男频网文");
        // 分类用主标题，不受副标题影响
        assert_eq!(category_title(raw), "生命3.0");
        assert_eq!(primary_category(&category_title(raw)), "其他");
        assert_eq!(category_title("金瓶梅：崇祯本"), "金瓶梅");
        assert_eq!(
            primary_category(&category_title("金瓶梅：崇祯本")),
            "经典文学"
        );
        // display_title 保留副标题，供展示用
        assert_eq!(display_title(raw), raw);
        assert_eq!(display_title("金瓶梅：崇祯本"), "金瓶梅：崇祯本");
    }

    // ---------------------------------------------------------- 标题工具

    #[test]
    fn display_title_handles_variants_and_fallback() {
        assert_eq!(display_title("三体(典藏纪念版)"), "三体");
        assert_eq!(display_title("三体 : 典藏版"), "三体");
        assert_eq!(display_title("  斗破苍穹  "), "斗破苍穹");
        // 括号在最前面时切出来为空，回退原文
        assert_eq!(display_title("（略）版斗破"), "（略）版斗破");
        assert_eq!(display_title(""), "");
    }

    #[test]
    fn category_title_handles_brackets_and_dashes() {
        assert_eq!(category_title("三体（典藏版）"), "三体");
        assert_eq!(category_title("三体【全三册】"), "三体");
        assert_eq!(category_title("三体[全三册]"), "三体");
        assert_eq!(category_title("三体 — 典藏版"), "三体");
        assert_eq!(category_title("三体 – 典藏版"), "三体");
        assert_eq!(category_title("  三体  "), "三体");
        assert_eq!(category_title(""), "");
    }

    #[test]
    fn core_key_strips_volumes_editions_and_ranges() {
        assert_eq!(core_key("三体（全三册）"), "三体");
        assert_eq!(core_key("三体[全三册]"), "三体");
        assert_eq!(core_key("三体（1-3）"), "三体");
        assert_eq!(core_key("斗破苍穹：典藏版"), "斗破苍穹");
        assert_eq!(core_key("斗破苍穹 典藏版 全本"), "斗破苍穹");
        assert_eq!(core_key("斗破苍穹 精校版 全本"), "斗破苍穹");
        assert_eq!(core_key("斗破苍穹 修订版"), "斗破苍穹");
        assert_eq!(core_key("三体 第1册"), "三体");
        assert_eq!(core_key("三体 第12卷"), "三体");
        assert_eq!(core_key("三体 全集"), "三体");
        assert_eq!(core_key("三体·典藏版"), "三体");
        assert_eq!(core_key("镖人1-10"), "镖人");
        assert_eq!(
            core_key("The Three-Body Problem = 三体"),
            "thethreebodyproblem"
        );
    }

    #[test]
    fn clean_text_and_clean_author() {
        assert_eq!(clean_text("  三体 \t\n 典藏版  "), "三体 典藏版");
        assert_eq!(clean_text("a\u{3000}b"), "a b");
        assert_eq!(clean_text(""), "");

        assert_eq!(clean_author("[美] 某某 ; 译者"), "某某");
        assert_eq!(clean_author("  ; 第二作者"), "");
        assert_eq!(clean_author("鲁迅"), "鲁迅");
        assert_eq!(clean_author(""), "");
        let long = "作".repeat(61);
        assert_eq!(clean_author(&long).chars().count(), 60);
    }

    // ---------------------------------------------------------- 过滤/规则

    #[test]
    fn hot_banned_samples() {
        assert!(is_hot_banned("知音 2023年第5期"));
        assert!(is_hot_banned("读者文摘 合集"));
        assert!(is_hot_banned("初中英语词汇手册"));
        assert!(is_hot_banned("全3册"));
        assert!(is_hot_banned("镖人1-10"));
        assert!(is_hot_banned("史记 一至七卷"));
        // 正常书名不误伤
        assert!(!is_hot_banned("三体"));
        assert!(!is_hot_banned("诡秘之主"));
        assert!(!is_hot_banned("盗墓笔记"));
        assert!(!is_hot_banned("斗破苍穹 全本"));
    }

    #[test]
    fn big_box_samples() {
        assert!(is_big_box("三体大全集"));
        assert!(is_big_box("三体全3册"));
        assert!(is_big_box("三体共12册"));
        assert!(is_big_box("三体套装共5册"));
        assert!(is_big_box("三体全12部"));
        assert!(!is_big_box("三体"));
        assert!(!is_big_box("三体全集"));
        assert!(!is_big_box("三体全本"));
    }

    #[test]
    fn bait_title_samples() {
        assert!(is_bait_title("震惊！无敌神级系统"));
        assert!(is_bait_title("必看爽文"));
        assert!(is_bait_title("超级爽文"));
        assert!(is_bait_title("逆天开挂"));
        assert!(is_bait_title("充满诱惑的都市"));
        assert!(!is_bait_title("三体"));
        assert!(!is_bait_title("诡秘之主"));
        assert!(!is_bait_title("盗墓笔记"));
    }

    #[test]
    fn rules_are_case_insensitive() {
        assert_eq!(primary_category("mango"), "经典文学");
        assert_eq!(primary_category("Mango"), "经典文学");
        assert_eq!(primary_category("mba"), "商业财会");
        assert_eq!(primary_category("mba 管理"), "商业财会");
    }

    // ---------------------------------------------------------- 家族与权重

    #[test]
    fn family_mapping_and_weights() {
        let cases = [
            ("男频网文", "webnovel"),
            ("无限流惊悚", "webnovel"),
            ("成人向加料", "webnovel"),
            ("悬疑盗墓推理", "suspense"),
            ("心理学自助", "psychology"),
            ("历史社科", "history"),
            ("经典文学", "literature"),
            ("科幻", "scifi"),
            ("商业财会", "business"),
            ("学习考证", "learning"),
            ("其他", "other"),
            ("未知分类", "other"),
        ];
        for (category, family) in cases {
            assert_eq!(family_of(category), family, "category={category}");
        }

        assert!((family_weight("男频网文") - 1.0).abs() < 1e-12);
        assert!((family_weight("悬疑盗墓推理") - 0.14 / MAX_WEIGHT).abs() < 1e-12);
        assert!((family_weight("科幻") - 0.04 / MAX_WEIGHT).abs() < 1e-12);
        // 未知分类归 other，权重 0.02
        assert!((family_weight("其他") - 0.02 / MAX_WEIGHT).abs() < 1e-12);
        assert!((family_weight("不存在的分类") - 0.02 / MAX_WEIGHT).abs() < 1e-12);
    }

    #[test]
    fn family_to_category_table() {
        assert_eq!(family_to_category("webnovel"), "男频网文");
        assert_eq!(family_to_category("suspense"), "悬疑盗墓推理");
        assert_eq!(family_to_category("psychology"), "心理学自助");
        assert_eq!(family_to_category("history"), "历史社科");
        assert_eq!(family_to_category("literature"), "经典文学");
        assert_eq!(family_to_category("business"), "商业财会");
        assert_eq!(family_to_category("scifi"), "科幻");
        assert_eq!(family_to_category("learning"), "学习考证");
        assert_eq!(family_to_category("other"), "其他");
        assert_eq!(family_to_category(""), "其他");
    }

    #[test]
    fn tables_are_consistent() {
        let names: Vec<&str> = RULES.iter().map(|(name, _)| *name).collect();
        assert_eq!(RULES.len(), 11);
        assert_eq!(
            names,
            vec![
                "成人向加料",
                "无限流惊悚",
                "男频网文",
                "悬疑盗墓推理",
                "心理学自助",
                "历史社科",
                "科幻",
                "诗歌散文",
                "经典文学",
                "商业财会",
                "学习考证",
            ]
        );
        for (name, _) in RULES {
            assert!(
                FAMILY_OF_CATEGORY.iter().any(|(c, _)| c == name),
                "分类规则「{name}」缺少家族映射"
            );
        }
        assert_eq!(MAX_WEIGHT, 0.46);
        assert_eq!(INTEREST_WEIGHTS.len(), 8);
        let max = INTEREST_WEIGHTS
            .iter()
            .map(|(_, w)| *w)
            .fold(0.0_f64, f64::max);
        assert!((max - MAX_WEIGHT).abs() < 1e-12);
        assert_eq!(DOUBAN_MIN_RATING, 8.0);
        assert_eq!(DOUBAN_MIN_VOTES, 200);
        assert_eq!(EDITIONS.len(), 18);
        assert_eq!(COLLECTION_AUTHORS.len(), 5);
        assert!(COLLECTION_AUTHORS.contains(&"东野圭吾"));
        assert_eq!(
            FAMILY_ORDER,
            &[
                "webnovel",
                "suspense",
                "psychology",
                "history",
                "literature",
                "learning",
                "business",
                "scifi",
            ]
        );
        // 家族 <-> 分类互相对得上
        for &(family, category) in FAMILY_TO_CATEGORY {
            assert_eq!(family_of(category), family);
            assert!(FAMILY_ORDER.contains(&family));
            assert!(INTEREST_WEIGHTS.iter().any(|(f, _)| *f == family));
        }
    }

    // ---------------------------------------------------------- 豆瓣/年份/作者

    #[test]
    fn category_from_tags_prefers_sections_and_strips_prefix() {
        assert_eq!(category_from_tags(&s(&["心理学"]), &[]), "心理学自助");
        // 栏目的优先级高于标签
        assert_eq!(
            category_from_tags(&s(&["商业"]), &s(&["心理学"])),
            "心理学自助"
        );
        // 不认识的栏目继续看标签
        assert_eq!(
            category_from_tags(&s(&["推理"]), &s(&["文化"])),
            "悬疑盗墓推理"
        );
        // 去掉「标签·」前缀
        assert_eq!(category_from_tags(&s(&["标签·历史"]), &[]), "历史社科");
        assert_eq!(category_from_tags(&s(&["标签·商业"]), &[]), "商业财会");
        assert_eq!(category_from_tags(&[], &s(&["社会纪实"])), "历史社科");
        assert_eq!(category_from_tags(&[], &[]), "其他");
        // DOUBAN_FAMILY 里没有「科幻」，认不出来就是其他
        assert_eq!(category_from_tags(&s(&["科幻"]), &[]), "其他");
    }

    #[test]
    fn douban_category_falls_back_to_title_and_abstract() {
        let by_tags = DoubanItem {
            title: "无关标题".into(),
            tags: s(&["推理"]),
            ..Default::default()
        };
        assert_eq!(douban_category(&by_tags), "悬疑盗墓推理");

        let by_sections = DoubanItem {
            title: "无关标题".into(),
            sections: s(&["中国史"]),
            ..Default::default()
        };
        assert_eq!(douban_category(&by_sections), "历史社科");

        let by_title = DoubanItem {
            title: "三体".into(),
            ..Default::default()
        };
        assert_eq!(douban_category(&by_title), "科幻");

        let by_abstract = DoubanItem {
            title: "印象深刻的书".into(),
            abstract_: "讲述心理学与情绪".into(),
            ..Default::default()
        };
        assert_eq!(douban_category(&by_abstract), "心理学自助");

        let unknown = DoubanItem {
            title: "某个完全不认识的标题".into(),
            abstract_: "一段介绍".into(),
            ..Default::default()
        };
        assert_eq!(douban_category(&unknown), "其他");
    }

    #[test]
    fn year_of_extracts_first_year() {
        assert_eq!(year_of("出版于 1998 年的书"), "1998");
        assert_eq!(year_of("2023年新版"), "2023");
        assert_eq!(year_of("2023-2024"), "2023");
        assert_eq!(year_of("编号12019"), "2019");
        assert_eq!(year_of("1899 年"), "");
        assert_eq!(year_of("2100 年"), "");
        assert_eq!(year_of("无年份"), "");
        assert_eq!(year_of(""), "");
    }

    #[test]
    fn author_hint_lookup() {
        assert_eq!(author_hint("剑来"), Some("烽火戏诸侯"));
        // 带版本括号的标题先 display_title 再查
        assert_eq!(author_hint("剑来（精校版）"), Some("烽火戏诸侯"));
        assert_eq!(author_hint("我在无限游戏里封神"), Some("壶鱼辣椒"));
        assert_eq!(author_hint("认识商业"), Some("威廉·尼克尔斯"));
        assert_eq!(author_hint("三体"), None);
        assert_eq!(author_hint(""), None);
    }

    #[test]
    fn hot_query_plan_orders_whitelist_then_relaxed() {
        let mut queries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        queries.insert("重生".into(), vec![]);
        queries.insert("商业".into(), vec![]);
        queries.insert("未知词".into(), vec![json!({"title": "x"})]);
        queries.insert("武侠".into(), vec![]);
        queries.insert("文学".into(), vec![]);
        queries.insert("心理学".into(), vec![]);
        queries.insert("会计".into(), vec![]);
        queries.insert("悬疑".into(), vec![json!({"title": "y"})]);
        queries.insert("玄幻".into(), vec![]);
        queries.insert("历史".into(), vec![]);

        let plan = hot_query_plan(&queries);
        let expected: Vec<(String, Vec<String>, String)> = vec![
            ("玄幻".into(), s(&["男频网文"]), "玄幻".into()),
            ("悬疑".into(), s(&["悬疑盗墓推理"]), "悬疑".into()),
            ("历史".into(), s(&["历史社科"]), "历史".into()),
            ("商业".into(), s(&["商业财会"]), "商业".into()),
            // 以下按快照键（BTreeMap 字典序）补
            ("会计".into(), s(&["商业财会"]), "会计".into()),
            ("心理学".into(), s(&["心理学自助"]), "心理学".into()),
            ("文学".into(), s(&["经典文学"]), "文学".into()),
            ("武侠".into(), s(&["男频网文", "经典文学"]), "武侠".into()),
            ("重生".into(), s(&["男频网文"]), "重生".into()),
        ];
        assert_eq!(plan, expected);
    }

    #[test]
    fn hot_query_plan_empty_and_relaxed_precedence() {
        let empty: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        assert!(hot_query_plan(&empty).is_empty());

        // 「仙侠」在 HOT_RELAXED 且不在 HOT_ALLOWED：用放宽后的两个分类
        let mut queries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        queries.insert("仙侠".into(), vec![]);
        let plan = hot_query_plan(&queries);
        assert_eq!(
            plan,
            vec![(
                "仙侠".to_string(),
                s(&["男频网文", "经典文学"]),
                "仙侠".to_string()
            )]
        );
    }
}
