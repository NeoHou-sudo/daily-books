//! 多维度标签体系（Python 版 `services/tags.py` 的 Rust 移植）。
//!
//! 一本书不该只有一个分类。这里用 6 个维度描述一本书：
//! 题材、基调、节奏、时代、受众、主题，每本命中 5~10 个标签。
//!
//! 标签只从书名 / 作者 / 备注里用规则匹配得到，不依赖网络和大模型，
//! 所以导入几万本也很快。
//!
//! 行为与 Python 实现逐条对齐：空标题 → 空；每维按规则顺序取到上限
//! （首条权重 1.0，其余 0.6）；题材用分类兜底；非虚构兜底；受众用分类兜底；
//! 不足 5 个时按序补时代/基调/节奏/主题；最多 10 个。

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

use crate::model::TagHit;
use crate::taxonomy::{clean_text, primary_category};

/// 维度 -> [标签: 匹配规则]。
///
/// 顺序有意义：先匹配到的优先，每维最多取 `MAX_PER_DIM` 个。
/// 维度顺序与 Python 字典插入顺序一致：genre、tone、pace、era、audience、theme。
pub const DIMENSIONS: &[(&str, &[(&str, &str)])] = &[
    (
        "genre",
        &[
            ("玄幻", r"玄幻|斗破|完美世界|遮天|辰东|天蚕土豆|大主宰|武动乾坤"),
            ("仙侠", r"仙侠|修仙|修真|剑来|凡人|诛仙|飞升|渡劫"),
            ("武侠", r"武侠|江湖|金庸|古龙|雪中悍刀行|一刀"),
            ("都市", r"都市|重生|官场|职场|总裁|豪门|商战"),
            ("历史", r"历史|秦汉|大明|三国|王朝|帝国|唐|宋|明|清|战国"),
            ("科幻", r"科幻|三体|沙丘|星际|赛博|宇宙|机器人|未来"),
            ("悬疑", r"悬疑|惊悚|恐怖|鬼|盗墓|诡|阴|尸|灵异"),
            ("推理", r"推理|侦探|东野圭吾|福尔摩斯|狄仁杰|案件|谋杀"),
            ("言情", r"言情|爱情|恋|婚|宠|撩"),
            ("军事", r"军事|战争|谍战|抗战|兵|军"),
            ("游戏", r"游戏|电竞|副本|系统|无限流|直播"),
            ("文学", r"文学|散文|诗歌|小说集|名著|经典"),
            ("纪实", r"纪实|传记|回忆录|口述|访谈"),
            ("心理", r"心理|情绪|焦虑|治愈|自控"),
        ],
    ),
    (
        "tone",
        &[
            ("热血", r"热血|爽文|逆袭|升级|战力|称霸|崛起"),
            ("黑暗", r"黑暗|恐怖|惊悚|死亡|绝望|血|诡"),
            ("治愈", r"治愈|温暖|温柔|日常|小确幸|疗愈"),
            ("轻松", r"轻松|搞笑|沙雕|欢乐|逗|萌"),
            ("虐心", r"虐|悲剧|遗憾|意难平|be"),
            ("沉重", r"沉重|史诗|苦难|时代|战争|灾难"),
            ("冷峻", r"冷峻|硬核|理性|纪实|真相"),
            ("荒诞", r"荒诞|讽刺|黑色幽默|魔幻现实"),
        ],
    ),
    (
        "pace",
        &[
            ("快节奏", r"爽文|打脸|无敌|系统|副本|直播|逆袭"),
            ("慢热", r"慢热|细腻|铺垫|长线|群像|史诗"),
            ("日常流", r"日常|生活|美食|种田|经营|开店"),
            ("单元剧", r"单元|短篇|故事集|系列"),
        ],
    ),
    (
        "era",
        &[
            ("古代", r"古代|朝代|秦汉|唐|宋|明|清|江湖|宫廷|王朝"),
            ("民国", r"民国|抗战|旧上海"),
            ("现代", r"现代|当代|都市|职场|现实"),
            ("未来", r"未来|科幻|星际|赛博|末世"),
            ("架空", r"架空|异世界|奇幻|大陆|帝国|魔法"),
        ],
    ),
    (
        "audience",
        &[
            ("男频", r"男频|男主|兄弟|热血|玄幻|仙侠|武侠|官场|军"),
            ("女频", r"女频|女主|爱情|宫廷|宅斗|宠|婚"),
            ("青少年", r"青少|校园|青春|成长|少年"),
            ("大众", r"通识|入门|科普|大众|历史|心理"),
        ],
    ),
    (
        "theme",
        &[
            ("成长", r"成长|少年|历练|修行|蜕变|觉醒"),
            ("复仇", r"复仇|报仇|清算|雪恨"),
            ("权谋", r"权谋|宫斗|朝堂|官场|政治|权术|斗争"),
            ("爱情", r"爱情|恋|婚|情深|告白"),
            ("友情", r"友情|兄弟|伙伴|团队|战友"),
            ("生存", r"生存|末日|灾难|逃杀|求生|废土"),
            ("冒险", r"冒险|探险|寻宝|秘境|旅"),
            ("救赎", r"救赎|原谅|和解|赎罪"),
            ("探索", r"探索|真相|秘密|谜|调查|考古"),
            ("知识", r"通识|入门|科普|教程|原理|指南"),
        ],
    ),
];

/// 每维最多取几个标签。基调/节奏/时代/受众是互斥的，一本书不可能
/// 同时「快节奏」又「慢热」，所以这些维度只取 1 个。
pub const MAX_PER_DIM: &[(&str, usize)] = &[
    ("genre", 2),
    ("theme", 2),
    ("tone", 1),
    ("pace", 1),
    ("era", 1),
    ("audience", 1),
];
pub const DEFAULT_PER_DIM: usize = 1;

/// 分类（旧体系的单一 category）直接映射成题材标签，保证每本书至少有 genre。
pub const CATEGORY_TO_GENRE: &[(&str, &str)] = &[
    ("男频网文", "玄幻"),
    ("无限流惊悚", "游戏"),
    ("悬疑盗墓推理", "悬疑"),
    ("心理学自助", "心理"),
    ("历史社科", "历史"),
    ("经典文学", "文学"),
    ("诗歌散文", "文学"),
    ("科幻", "科幻"),
    ("商业财会", "商业"),
    ("学习考证", "学习"),
    ("其他", ""),
];

/// 分类 -> 受众，比规则匹配可靠。
pub const CATEGORY_TO_AUDIENCE: &[(&str, &str)] = &[
    ("男频网文", "男频"),
    ("无限流惊悚", "男频"),
    ("悬疑盗墓推理", "大众"),
    ("心理学自助", "心理"),
    ("历史社科", "大众"),
    ("经典文学", "大众"),
    ("诗歌散文", "大众"),
    ("科幻", "大众"),
    ("商业财会", "大众"),
    ("学习考证", "大众"),
    ("其他", "大众"),
];

/// 题材 -> 默认时代。规则匹配不到时按这个推断。
pub const GENRE_ERA: &[(&str, &str)] = &[
    ("玄幻", "架空"),
    ("仙侠", "架空"),
    ("武侠", "古代"),
    ("历史", "古代"),
    ("科幻", "未来"),
    ("游戏", "架空"),
    ("军事", "现代"),
    ("都市", "现代"),
    ("心理", "现代"),
    ("商业", "现代"),
    ("学习", "现代"),
    ("文学", "现代"),
    ("纪实", "现代"),
    ("言情", "现代"),
    ("悬疑", "现代"),
    ("推理", "现代"),
];

/// 题材 -> 默认基调。规则匹配不到时按这个推断。
pub const GENRE_TONE: &[(&str, &str)] = &[
    ("玄幻", "热血"),
    ("仙侠", "热血"),
    ("武侠", "热血"),
    ("军事", "热血"),
    ("游戏", "热血"),
    ("悬疑", "冷峻"),
    ("推理", "冷峻"),
    ("恐怖", "黑暗"),
    ("文学", "沉重"),
    ("纪实", "理性"),
    ("心理", "理性"),
    ("商业", "理性"),
    ("学习", "理性"),
    ("历史", "沉重"),
    ("科幻", "冷峻"),
];

/// 心理/商业/学习等非虚构提示（Python 里未加 re.I，这里保持默认区分大小写）。
static NONFICTION_HINT: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"心理|自助|商业|经济|管理|会计|考试|教程|通识|科普|历史")
        .build()
        .expect("非虚构提示正则无效")
});

/// 预编译后的单维规则。
struct CompiledDim {
    name: &'static str,
    rules: Vec<(&'static str, Regex)>,
}

/// 全部维度规则预编译（区分大小写关闭，对齐 Python `re.I`）。
static COMPILED: LazyLock<Vec<CompiledDim>> = LazyLock::new(|| {
    DIMENSIONS
        .iter()
        .map(|&(dim, rules)| CompiledDim {
            name: dim,
            rules: rules
                .iter()
                .map(|&(tag, pattern)| {
                    let re = RegexBuilder::new(pattern)
                        .case_insensitive(true)
                        .build()
                        .unwrap_or_else(|e| panic!("标签规则正则无效 {dim}/{tag}: {e}"));
                    (tag, re)
                })
                .collect(),
        })
        .collect()
});

fn lookup(table: &[(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|&&(k, _)| k == key)
        .map(|&(_, value)| value)
}

fn max_per_dim(dimension: &str) -> usize {
    MAX_PER_DIM
        .iter()
        .find(|&&(dim, _)| dim == dimension)
        .map(|&(_, limit)| limit)
        .unwrap_or(DEFAULT_PER_DIM)
}

/// 在一个维度里按规则顺序匹配，最多返回 `MAX_PER_DIM` 个标签。
fn match_dimension(text: &str, dimension: &str) -> Vec<&'static str> {
    let Some(compiled) = COMPILED.iter().find(|d| d.name == dimension) else {
        return Vec::new();
    };
    let limit = max_per_dim(dimension);
    let mut hits: Vec<&'static str> = Vec::new();
    for (tag, re) in &compiled.rules {
        if hits.contains(tag) {
            continue;
        }
        if re.is_match(text) {
            hits.push(tag);
            if hits.len() >= limit {
                break;
            }
        }
    }
    hits
}

/// 给一本书打多维标签，返回 `[(维度, 标签, 权重), ...]`（以 `TagHit` 表示）。
///
/// 权重：主匹配 1.0，次匹配 0.6。用权重而不是 0/1，是为了让
/// 「这本书是玄幻，也带一点武侠」这种关系能被口味模型区分开。
pub fn tag_book(title: &str, author: &str, category: &str) -> Vec<TagHit> {
    tag_book_with_note(title, author, category, "")
}

/// 同 [`tag_book`]，额外把备注（推荐理由 / 简介）纳入匹配文本。
pub fn tag_book_with_note(
    title: &str,
    author: &str,
    category: &str,
    note: &str,
) -> Vec<TagHit> {
    let title = clean_text(title);
    if title.is_empty() {
        return Vec::new();
    }
    let category = if category.is_empty() {
        primary_category(&title)
    } else {
        category.to_string()
    };
    // 匹配文本：书名权重最高，作者/备注只作补充
    let text = format!("{} {} {}", title, clean_text(author), clean_text(note));

    let mut tags: Vec<TagHit> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for dimension in DIMENSIONS {
        let hits = match_dimension(&text, dimension.0);
        for (index, tag) in hits.into_iter().enumerate() {
            let key = format!("{}:{}", dimension.0, tag);
            if seen.contains(&key) {
                continue;
            }
            seen.insert(key);
            tags.push(TagHit {
                dim: dimension.0.to_string(),
                tag: tag.to_string(),
                w: if index == 0 { 1.0 } else { 0.6 },
            });
        }
    }

    // 题材兜底：规则没匹配上题材时，用分类映射
    if !tags.iter().any(|t| t.dim == "genre") {
        let genre = lookup(CATEGORY_TO_GENRE, &category).unwrap_or("");
        if !genre.is_empty() {
            tags.push(TagHit {
                dim: "genre".to_string(),
                tag: genre.to_string(),
                w: 1.0,
            });
            seen.insert(format!("genre:{genre}"));
        }
    }

    // 非虚构兜底：心理/商业/学习类书常常一个基调都匹配不到
    if NONFICTION_HINT.is_match(&text) {
        if !tags.iter().any(|t| t.dim == "tone") {
            tags.push(TagHit {
                dim: "tone".to_string(),
                tag: "理性".to_string(),
                w: 1.0,
            });
        }
        if !tags.iter().any(|t| t.dim == "theme") {
            tags.push(TagHit {
                dim: "theme".to_string(),
                tag: "知识".to_string(),
                w: 0.8,
            });
        }
    }

    // 受众兜底：用分类映射，比关键词猜更准
    if !tags.iter().any(|t| t.dim == "audience") {
        let audience = lookup(CATEGORY_TO_AUDIENCE, &category).unwrap_or("大众");
        if !audience.is_empty() {
            tags.push(TagHit {
                dim: "audience".to_string(),
                tag: audience.to_string(),
                w: 0.7,
            });
            seen.insert(format!("audience:{audience}"));
        }
    }

    // 仍不足 5 个才用兜底，权重压低；时代和基调优先按题材推断
    let fallbacks: [(&str, &str, f64); 4] = {
        let main_genre = tags
            .iter()
            .find(|t| t.dim == "genre")
            .map(|t| t.tag.as_str())
            .unwrap_or("");
        [
            ("era", lookup(GENRE_ERA, main_genre).unwrap_or("现代"), 0.4),
            ("tone", lookup(GENRE_TONE, main_genre).unwrap_or("理性"), 0.4),
            ("pace", "慢热", 0.35),
            ("theme", "探索", 0.35),
        ]
    };
    for (dimension, tag, weight) in fallbacks {
        if tags.len() >= 5 {
            break;
        }
        // 该维度已经有标签就不要再补，否则会出现「快节奏 + 慢热」这种矛盾组合
        if tags.iter().any(|t| t.dim == dimension) {
            continue;
        }
        let key = format!("{dimension}:{tag}");
        if !seen.contains(&key) {
            seen.insert(key);
            tags.push(TagHit {
                dim: dimension.to_string(),
                tag: tag.to_string(),
                w: weight,
            });
        }
    }

    if tags.len() > 10 {
        tags.truncate(10);
    }
    tags
}

/// 只要标签键（`维度:标签`），用于口味模型。
pub fn tag_keys(title: &str, author: &str, category: &str) -> Vec<String> {
    tag_book(title, author, category)
        .into_iter()
        .map(|t| format!("{}:{}", t.dim, t.tag))
        .collect()
}

/// 所有可用的 `(维度, 标签)`，给后台做筛选和统计。
pub fn all_tag_labels() -> Vec<(&'static str, &'static str)> {
    DIMENSIONS
        .iter()
        .flat_map(|&(dimension, rules)| {
            rules.iter().map(move |&(tag, _)| (dimension, tag))
        })
        .collect()
}

/// 把标签拼成一句人话，用于前端展示。
pub fn summarise(tags: &[TagHit]) -> String {
    tags.iter()
        .map(|t| t.tag.as_str())
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dim_of<'a>(tags: &'a [TagHit], dim: &str) -> Vec<&'a str> {
        tags.iter()
            .filter(|t| t.dim == dim)
            .map(|t| t.tag.as_str())
            .collect()
    }

    fn weight_of(tags: &[TagHit], dim: &str, tag: &str) -> Option<f64> {
        tags.iter()
            .find(|t| t.dim == dim && t.tag == tag)
            .map(|t| t.w)
    }

    // ------------------------------------------------------------ 旧测试对齐

    #[test]
    fn test_book_gets_five_to_ten_tags() {
        for (title, category) in [
            ("剑来", "男频网文"),
            ("三体", "科幻"),
            ("盗墓笔记", "悬疑盗墓推理"),
            ("蛤蟆先生去看心理医生", "心理学自助"),
        ] {
            let tags = tag_book(title, "", category);
            assert!(
                (5..=10).contains(&tags.len()),
                "{title} 只打了 {} 个标签：{tags:?}",
                tags.len()
            );
        }
    }

    #[test]
    fn test_tags_span_multiple_dimensions() {
        // 不能所有标签都落在同一个维度里
        let tags = tag_book("剑来", "", "男频网文");
        let dims: std::collections::HashSet<&str> =
            tags.iter().map(|t| t.dim.as_str()).collect();
        assert!(dims.len() >= 4, "维度不足 4 个：{dims:?}");
    }

    #[test]
    fn test_mutually_exclusive_dimensions_not_contradictory() {
        // 基调/节奏/时代/受众各只能有一个标签，不能既快节奏又慢热
        for (title, category) in [
            ("欢迎进入梦魇直播间", "无限流惊悚"),
            ("剑来", "男频网文"),
        ] {
            let tags = tag_book(title, "", category);
            for dim in ["tone", "pace", "era", "audience"] {
                let hits = dim_of(&tags, dim);
                assert!(
                    hits.len() <= 1,
                    "{title} 的 {dim} 出现多个：{hits:?}"
                );
            }
        }
    }

    #[test]
    fn test_genre_inferred_for_sci_fi() {
        let tags = tag_book("三体", "", "科幻");
        assert_eq!(dim_of(&tags, "genre"), vec!["科幻"]);
        assert_eq!(dim_of(&tags, "era"), vec!["未来"]);
    }

    #[test]
    fn test_unknown_title_still_gets_minimum_tags() {
        let tags = tag_book("一本完全不认识的书", "", "其他");
        assert!(tags.len() >= 5, "未知书只打了 {} 个标签：{tags:?}", tags.len());
    }

    #[test]
    fn test_empty_title_returns_nothing() {
        assert!(tag_book("", "", "").is_empty());
        assert!(tag_book("   \t\n ", "", "科幻").is_empty());
        assert!(tag_book_with_note("", "某作者", "科幻", "悬疑推理").is_empty());
    }

    #[test]
    fn test_all_dimensions_have_rules() {
        let names: std::collections::HashSet<&str> =
            DIMENSIONS.iter().map(|(name, _)| *name).collect();
        let expected: std::collections::HashSet<&str> =
            ["genre", "tone", "pace", "era", "audience", "theme"]
                .into_iter()
                .collect();
        assert_eq!(names, expected);
        for (name, rules) in DIMENSIONS {
            assert!(!rules.is_empty(), "{name} 维度没有规则");
            // 同一维内标签不重复
            let mut seen = std::collections::HashSet::new();
            for &(tag, pattern) in rules.iter() {
                assert!(seen.insert(tag), "{name} 维度标签重复：{tag}");
                assert!(!pattern.is_empty(), "{name}/{tag} 规则为空");
            }
        }
        // 维度顺序与 Python 字典一致
        let order: Vec<&str> = DIMENSIONS.iter().map(|(name, _)| *name).collect();
        assert_eq!(
            order,
            vec!["genre", "tone", "pace", "era", "audience", "theme"]
        );
        // 全部规则可编译，共 45 个标签
        assert_eq!(COMPILED.len(), 6);
        let labels = all_tag_labels();
        assert_eq!(labels.len(), 45);
        assert_eq!(
            labels.len(),
            DIMENSIONS.iter().map(|(_, r)| r.len()).sum::<usize>()
        );
    }

    #[test]
    fn test_all_tag_labels_contents() {
        let labels = all_tag_labels();
        // 每个维度的标签数量和顺序都与 Python 一致
        let counts: Vec<(&str, usize)> = DIMENSIONS
            .iter()
            .map(|(dim, rules)| (*dim, rules.len()))
            .collect();
        assert_eq!(
            counts,
            vec![
                ("genre", 14),
                ("tone", 8),
                ("pace", 4),
                ("era", 5),
                ("audience", 4),
                ("theme", 10),
            ]
        );
        assert!(labels.contains(&("genre", "玄幻")));
        assert!(labels.contains(&("genre", "心理")));
        assert!(labels.contains(&("tone", "虐心")));
        assert!(labels.contains(&("pace", "快节奏")));
        assert!(labels.contains(&("era", "架空")));
        assert!(labels.contains(&("audience", "青少年")));
        assert!(labels.contains(&("theme", "知识")));
        assert_eq!(labels.first().copied(), Some(("genre", "玄幻")));
        assert_eq!(labels.last().copied(), Some(("theme", "知识")));
    }

    // ------------------------------------------------------------ 权重与上限

    #[test]
    fn test_jianlai_weights_and_order() {
        let tags = tag_book("剑来", "", "男频网文");
        // 规则命中：仙侠（genre 第一条 1.0）；受众兜底 0.7；时代/基调/节奏兜底
        assert_eq!(
            tag_keys("剑来", "", "男频网文"),
            vec![
                "genre:仙侠",
                "audience:男频",
                "era:架空",
                "tone:热血",
                "pace:慢热",
            ]
        );
        assert_eq!(weight_of(&tags, "genre", "仙侠"), Some(1.0));
        assert_eq!(weight_of(&tags, "audience", "男频"), Some(0.7));
        assert_eq!(weight_of(&tags, "era", "架空"), Some(0.4));
        assert_eq!(weight_of(&tags, "tone", "热血"), Some(0.4));
        assert_eq!(weight_of(&tags, "pace", "慢热"), Some(0.35));
    }

    #[test]
    fn test_genre_max_two_first_full_second_partial() {
        // 同时命中 玄幻/仙侠/武侠三条规则，只取前两条：1.0 与 0.6
        let tags = tag_book("玄幻仙侠武侠", "", "男频网文");
        assert_eq!(dim_of(&tags, "genre"), vec!["玄幻", "仙侠"]);
        assert_eq!(weight_of(&tags, "genre", "玄幻"), Some(1.0));
        assert_eq!(weight_of(&tags, "genre", "仙侠"), Some(0.6));
    }

    #[test]
    fn test_theme_max_two_first_full_second_partial() {
        let tags = tag_book("成长复仇权谋", "", "男频网文");
        assert_eq!(dim_of(&tags, "theme"), vec!["成长", "复仇"]);
        assert_eq!(weight_of(&tags, "theme", "成长"), Some(1.0));
        assert_eq!(weight_of(&tags, "theme", "复仇"), Some(0.6));
    }

    #[test]
    fn test_single_per_dimension_dimensions_take_first_rule_only() {
        let tone = tag_book("热血黑暗治愈轻松", "", "其他");
        assert_eq!(dim_of(&tone, "tone"), vec!["热血"]);
        assert_eq!(weight_of(&tone, "tone", "热血"), Some(1.0));

        let pace = tag_book("爽文慢热日常单元", "", "其他");
        assert_eq!(dim_of(&pace, "pace"), vec!["快节奏"]);
        assert_eq!(weight_of(&pace, "pace", "快节奏"), Some(1.0));

        let era = tag_book("古代民国现代未来架空", "", "其他");
        assert_eq!(dim_of(&era, "era"), vec!["古代"]);
        assert_eq!(weight_of(&era, "era", "古代"), Some(1.0));

        let audience = tag_book("男频女频青少年大众", "", "其他");
        assert_eq!(dim_of(&audience, "audience"), vec!["男频"]);
        assert_eq!(weight_of(&audience, "audience", "男频"), Some(1.0));
    }

    #[test]
    fn test_case_insensitive_rules() {
        // Python 是 re.I：`be` 也应命中大写 BE
        let tags = tag_book("BE美学", "", "其他");
        assert_eq!(dim_of(&tags, "tone"), vec!["虐心"]);
        assert_eq!(weight_of(&tags, "tone", "虐心"), Some(1.0));
    }

    // ------------------------------------------------------------ 匹配文本与分类

    #[test]
    fn test_author_is_included_in_match_text() {
        let tags = tag_book("一本没有关键字的小说", "辰东", "其他");
        assert_eq!(dim_of(&tags, "genre"), vec!["玄幻"]);
        assert_eq!(weight_of(&tags, "genre", "玄幻"), Some(1.0));
    }

    #[test]
    fn test_note_is_included_and_cleaned() {
        let tags = tag_book_with_note(
            "一本没有关键字的小说",
            "  某  作者 ",
            "其他",
            "  这是一段\n悬疑推理  简介 ",
        );
        assert_eq!(dim_of(&tags, "genre"), vec!["悬疑", "推理"]);
        assert_eq!(weight_of(&tags, "genre", "悬疑"), Some(1.0));
        assert_eq!(weight_of(&tags, "genre", "推理"), Some(0.6));
        // tag_book 等价于 note 为空
        assert_eq!(
            tag_book("三体", "刘慈欣", "科幻"),
            tag_book_with_note("三体", "刘慈欣", "科幻", "")
        );
    }

    #[test]
    fn test_empty_category_uses_primary_category() {
        // primary_category("剑来") == "男频网文"
        assert_eq!(
            tag_book("剑来", "", ""),
            tag_book("剑来", "", "男频网文")
        );
        assert_eq!(
            tag_book("三体", "", ""),
            tag_book("三体", "", "科幻")
        );
    }

    #[test]
    fn test_category_genre_fallback() {
        // 书名规则完全不命中题材时，用分类兜底（权重 1.0）
        let tags = tag_book("一本没有关键字的小说", "", "悬疑盗墓推理");
        assert_eq!(dim_of(&tags, "genre"), vec!["悬疑"]);
        assert_eq!(weight_of(&tags, "genre", "悬疑"), Some(1.0));
    }

    #[test]
    fn test_category_other_has_no_genre_fallback() {
        let tags = tag_book("一本完全没有关键字的小说", "", "其他");
        assert!(dim_of(&tags, "genre").is_empty(), "其他 不应映射出题材：{tags:?}");
        assert_eq!(tags.len(), 5);
        assert_eq!(
            tag_keys("一本完全没有关键字的小说", "", "其他"),
            vec![
                "audience:大众",
                "era:现代",
                "tone:理性",
                "pace:慢热",
                "theme:探索",
            ]
        );
        assert_eq!(weight_of(&tags, "audience", "大众"), Some(0.7));
        assert_eq!(weight_of(&tags, "era", "现代"), Some(0.4));
        assert_eq!(weight_of(&tags, "tone", "理性"), Some(0.4));
        assert_eq!(weight_of(&tags, "pace", "慢热"), Some(0.35));
        assert_eq!(weight_of(&tags, "theme", "探索"), Some(0.35));
    }

    #[test]
    fn test_unknown_category_defaults_to_dazhong_audience() {
        // 分类不在映射表里：题材不兜底、受众默认「大众」、其余按无题材兜底
        let tags = tag_book("一本完全没有关键字的小说", "", "未分类");
        assert!(dim_of(&tags, "genre").is_empty());
        assert_eq!(dim_of(&tags, "audience"), vec!["大众"]);
        assert_eq!(weight_of(&tags, "audience", "大众"), Some(0.7));
        assert_eq!(tags.len(), 5);
    }

    // ------------------------------------------------------------ 非虚构兜底

    #[test]
    fn test_nonfiction_fallback_for_psychology_book() {
        let tags = tag_book("蛤蟆先生去看心理医生", "", "心理学自助");
        assert_eq!(dim_of(&tags, "genre"), vec!["心理"]);
        assert_eq!(weight_of(&tags, "genre", "心理"), Some(1.0));
        // 非虚构兜底：tone 理性 1.0、theme 知识 0.8
        assert_eq!(dim_of(&tags, "tone"), vec!["理性"]);
        assert_eq!(weight_of(&tags, "tone", "理性"), Some(1.0));
        assert_eq!(dim_of(&tags, "theme"), vec!["知识"]);
        assert_eq!(weight_of(&tags, "theme", "知识"), Some(0.8));
        // 书名里的「心理」直接命中受众规则「大众」（先于分类兜底）
        assert_eq!(dim_of(&tags, "audience"), vec!["大众"]);
        assert_eq!(weight_of(&tags, "audience", "大众"), Some(1.0));
        // 仍不足 5 个补 era（题材 心理 -> 现代 0.4），正好凑够 5 个
        assert_eq!(dim_of(&tags, "era"), vec!["现代"]);
        assert_eq!(weight_of(&tags, "era", "现代"), Some(0.4));
        assert_eq!(tags.len(), 5);
    }

    #[test]
    fn test_category_audience_fallback_for_psychology_category() {
        // 「情绪管理」不命中任何受众规则，走分类映射：心理学自助 -> 心理（0.7）
        let tags = tag_book("情绪管理", "", "心理学自助");
        assert_eq!(dim_of(&tags, "genre"), vec!["心理"]);
        assert_eq!(dim_of(&tags, "tone"), vec!["理性"]);
        assert_eq!(weight_of(&tags, "tone", "理性"), Some(1.0));
        assert_eq!(dim_of(&tags, "theme"), vec!["知识"]);
        assert_eq!(weight_of(&tags, "theme", "知识"), Some(0.8));
        assert_eq!(dim_of(&tags, "audience"), vec!["心理"]);
        assert_eq!(weight_of(&tags, "audience", "心理"), Some(0.7));
        assert_eq!(dim_of(&tags, "era"), vec!["现代"]);
        assert_eq!(tags.len(), 5);
    }

    #[test]
    fn test_nonfiction_fallback_does_not_override_existing_dims() {
        // 已有 tone:治愈、theme:探索：非虚构兜底不再补 理性 / 知识
        let tags = tag_book("心理治愈探索真相", "", "心理学自助");
        assert_eq!(dim_of(&tags, "tone"), vec!["治愈"]);
        assert_eq!(weight_of(&tags, "tone", "治愈"), Some(1.0));
        assert_eq!(dim_of(&tags, "theme"), vec!["探索"]);
        assert_eq!(weight_of(&tags, "theme", "探索"), Some(1.0));
        assert_eq!(weight_of(&tags, "theme", "知识"), None);
        assert_eq!(weight_of(&tags, "tone", "理性"), None);
    }

    #[test]
    fn test_nonfiction_fallback_adds_only_missing_dim() {
        // 主题已有「探索」→ 只补 tone:理性，不补 theme:知识
        let tags = tag_book("历史探索", "", "其他");
        assert_eq!(dim_of(&tags, "genre"), vec!["历史"]);
        assert_eq!(dim_of(&tags, "audience"), vec!["大众"]);
        assert_eq!(dim_of(&tags, "theme"), vec!["探索"]);
        assert_eq!(dim_of(&tags, "tone"), vec!["理性"]);
        assert_eq!(weight_of(&tags, "tone", "理性"), Some(1.0));
        assert_eq!(weight_of(&tags, "theme", "知识"), None);
        // 题材 历史 的兜底时代是 古代，正好补到第 5 个
        assert_eq!(dim_of(&tags, "era"), vec!["古代"]);
        assert_eq!(tags.len(), 5);
    }

    // ------------------------------------------------------------ 不足 5 个的兜底

    #[test]
    fn test_fallback_fills_missing_dims_only() {
        // 规则已命中 tone:热血、pace:快节奏、era:古代；受众兜底 大众；只缺 theme
        let tags = tag_book("爽文古代", "", "其他");
        assert_eq!(dim_of(&tags, "tone"), vec!["热血"]);
        assert_eq!(dim_of(&tags, "pace"), vec!["快节奏"]);
        assert_eq!(dim_of(&tags, "era"), vec!["古代"]);
        assert_eq!(dim_of(&tags, "audience"), vec!["大众"]);
        // 兜底不能补出矛盾的 慢热/现代/理性，只能补 theme:探索
        assert_eq!(dim_of(&tags, "theme"), vec!["探索"]);
        assert_eq!(weight_of(&tags, "theme", "探索"), Some(0.35));
        assert_eq!(tags.len(), 5);
        assert_eq!(dim_of(&tags, "pace"), vec!["快节奏"]);
        assert_eq!(dim_of(&tags, "era"), vec!["古代"]);
        assert_eq!(dim_of(&tags, "tone"), vec!["热血"]);
    }

    #[test]
    fn test_fallback_uses_genre_specific_era_and_tone() {
        // 三体 → 科幻 → era 未来、tone 冷峻，再补 pace 慢热
        let tags = tag_book("三体", "", "科幻");
        assert_eq!(dim_of(&tags, "genre"), vec!["科幻"]);
        assert_eq!(dim_of(&tags, "era"), vec!["未来"]);
        assert_eq!(dim_of(&tags, "tone"), vec!["冷峻"]);
        assert_eq!(dim_of(&tags, "pace"), vec!["慢热"]);
        assert_eq!(weight_of(&tags, "era", "未来"), Some(0.4));
        assert_eq!(weight_of(&tags, "tone", "冷峻"), Some(0.4));
        assert_eq!(weight_of(&tags, "pace", "慢热"), Some(0.35));
        assert_eq!(tags.len(), 5);
    }

    #[test]
    fn test_no_fallback_when_already_five() {
        // 欢迎进入梦魇直播间：游戏(规则) + 快节奏 + 男频(受众兜底) + 架空 + 热血 = 5
        let tags = tag_book("欢迎进入梦魇直播间", "", "无限流惊悚");
        assert_eq!(tags.len(), 5);
        assert_eq!(dim_of(&tags, "genre"), vec!["游戏"]);
        assert_eq!(dim_of(&tags, "pace"), vec!["快节奏"]);
        assert_eq!(dim_of(&tags, "era"), vec!["架空"]);
        assert_eq!(dim_of(&tags, "tone"), vec!["热血"]);
        assert_eq!(dim_of(&tags, "audience"), vec!["男频"]);
        // 不会再多补 theme
        assert!(dim_of(&tags, "theme").is_empty());
    }

    #[test]
    fn test_result_never_exceeds_ten() {
        // 尽量命中多个维度
        let tags = tag_book(
            "玄幻仙侠都市古代快节奏热血男频成长复仇权谋",
            "",
            "男频网文",
        );
        assert!(tags.len() <= 10, "标签超过 10 个：{}", tags.len());
        assert!(!tags.is_empty());
    }

    // ------------------------------------------------------------ keys / summarise

    #[test]
    fn test_tag_keys_matches_tag_book() {
        let tags = tag_book("三体", "刘慈欣", "科幻");
        let keys: Vec<String> = tags.iter().map(|t| format!("{}:{}", t.dim, t.tag)).collect();
        assert_eq!(tag_keys("三体", "刘慈欣", "科幻"), keys);
        assert_eq!(tag_keys("", "", ""), Vec::<String>::new());
    }

    #[test]
    fn test_summarise() {
        let tags = tag_book("三体", "", "科幻");
        assert_eq!(
            summarise(&tags),
            tags.iter()
                .map(|t| t.tag.as_str())
                .collect::<Vec<_>>()
                .join(" · ")
        );
        assert_eq!(summarise(&tags), "科幻 · 大众 · 未来 · 冷峻 · 慢热");
        assert_eq!(summarise(&[]), "");
    }

    #[test]
    fn test_tag_hit_serializes_to_contract_fields() {
        let tags = tag_book("剑来", "", "男频网文");
        let json = serde_json::to_string(&tags[0]).expect("TagHit 应可序列化");
        assert!(json.contains("\"dim\":\"genre\""), "序列化缺 dim：{json}");
        assert!(json.contains("\"tag\":\"仙侠\""), "序列化缺 tag：{json}");
        assert!(json.contains("\"w\":1.0"), "序列化缺 w：{json}");
    }
}
