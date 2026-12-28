//! 多维口味 + 图传播（v3.8 AC9）。
//!
//! 不训练的图算法：把「书 ↔ 标签 / 作者 / 类型 / 家族」建成二部图，
//! 从用户书库和下载记录（种子书）出发做个性化 PageRank（阻尼 0.85，迭代 20 次），
//! 得到每本候选书的「口味接近度」。
//!
//! 和常见「按标签数数」的区别：
//! - 特征边按热度稀释（特征下挂的书越多，每本书从它分到的越少），
//!   所以「同作者」比「同一个烂大街标签」更有分量；
//! - 口味维度包括题材 / 基调 / 时代 / 受众 / 节奏等标签、作者、类型、家族，
//!   不再只看家族占比。

use std::collections::HashMap;

use crate::{tags, taxonomy};

/// 图传播阻尼系数。
const DAMPING: f64 = 0.85;
/// 迭代次数。
const ITERATIONS: usize = 20;
/// 最多返回几个高权重题材标签（派生搜索词用）。
const TOP_TAGS: usize = 8;

/// 图里的一本书。
#[derive(Debug, Clone, Default)]
pub struct GraphBook {
    pub key: String,
    pub title: String,
    pub author: String,
    pub category: String,
    /// 种子权重：书库里的书 1.0，下载记录 0.8；候选书 0.0。
    pub weight: f64,
}

/// 图传播结果。
#[derive(Debug, Clone, Default)]
pub struct GraphResult {
    /// 候选 key → 图传播分（0~1，最高的为 1）。
    pub scores: HashMap<String, f64>,
    /// 图传播分最高的题材标签（按分数降序）。
    pub top_tags: Vec<String>,
}

/// 一本书在图里连到哪些特征节点。
fn features_of(book: &GraphBook) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags::tag_book(&book.title, &book.author, &book.category) {
        out.push(format!("tag:{}:{}", tag.dim, tag.tag));
    }
    let author_key = taxonomy::author_key(&book.author);
    if !author_key.is_empty() {
        out.push(format!("author:{author_key}"));
    }
    let category = if book.category.trim().is_empty() {
        taxonomy::category_title(&book.title)
    } else {
        book.category.clone()
    };
    let primary = taxonomy::primary_category(&category);
    if !primary.is_empty() {
        out.push(format!("cat:{primary}"));
        let family = taxonomy::family_of(&primary);
        if !family.is_empty() {
            out.push(format!("family:{family}"));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// 对一批书（种子 + 候选）做图传播。
pub fn propagate(books: &[GraphBook]) -> GraphResult {
    // 按 key 去重：同一本书既是种子又是候选时，只留一份（权重取大的）。
    let mut index_of: HashMap<String, usize> = HashMap::new();
    let mut unique: Vec<GraphBook> = Vec::with_capacity(books.len());
    for book in books {
        let dedupe_key = if book.key.is_empty() {
            book.title.clone()
        } else {
            book.key.clone()
        };
        if let Some(&index) = index_of.get(&dedupe_key) {
            if book.weight > unique[index].weight {
                unique[index].weight = book.weight;
            }
            continue;
        }
        index_of.insert(dedupe_key, unique.len());
        unique.push(book.clone());
    }
    let total_seed: f64 = unique.iter().map(|b| b.weight.max(0.0)).sum();
    if total_seed <= 0.0 || unique.is_empty() {
        return GraphResult::default();
    }

    let feats: Vec<Vec<String>> = unique.iter().map(|b| features_of(b)).collect();
    let mut feature_books: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, list) in feats.iter().enumerate() {
        for feature in list {
            feature_books
                .entry(feature.clone())
                .or_default()
                .push(index);
        }
    }

    let seed_vec: Vec<f64> = unique
        .iter()
        .map(|b| b.weight.max(0.0) / total_seed)
        .collect();
    let mut book_score: Vec<f64> = seed_vec.clone();
    let mut feature_score: HashMap<String, f64> = HashMap::new();

    for _ in 0..ITERATIONS {
        // 特征分 = 它下面所有书的分数的平均值（热度稀释）。
        for (feature, indices) in &feature_books {
            let sum: f64 = indices.iter().map(|&i| book_score[i]).sum();
            feature_score.insert(feature.clone(), sum / indices.len() as f64);
        }
        let mut next: Vec<f64> = vec![0.0; unique.len()];
        for (index, list) in feats.iter().enumerate() {
            let incoming: f64 = if list.is_empty() {
                0.0
            } else {
                list.iter()
                    .map(|f| feature_score.get(f).copied().unwrap_or(0.0))
                    .sum::<f64>()
                    / list.len() as f64
            };
            next[index] = (1.0 - DAMPING) * seed_vec[index] + DAMPING * incoming;
        }
        book_score = next;
    }

    let max_candidate = unique
        .iter()
        .enumerate()
        .filter(|(_, b)| b.weight <= 0.0)
        .map(|(i, _)| book_score[i])
        .fold(0.0_f64, f64::max);
    let mut scores: HashMap<String, f64> = HashMap::new();
    if max_candidate > 0.0 {
        for (index, book) in unique.iter().enumerate() {
            if book.weight <= 0.0 && !book.key.is_empty() {
                scores.insert(
                    book.key.clone(),
                    (book_score[index] / max_candidate).clamp(0.0, 1.0),
                );
            }
        }
    }

    // 只取「题材」维度（genre）的标签当搜索词：基调 / 受众 / 节奏这类词拿去搜书没意义。
    let mut tag_scores: Vec<(&str, f64)> = feature_score
        .iter()
        .filter(|(feature, _)| feature.starts_with("tag:genre:"))
        .map(|(feature, score)| (feature.as_str(), *score))
        .collect();
    tag_scores.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let top_tags = tag_scores
        .into_iter()
        .filter_map(|(feature, _)| feature.splitn(3, ':').nth(2))
        .filter(|tag| !tag.is_empty())
        .take(TOP_TAGS)
        .map(str::to_string)
        .collect();

    GraphResult { scores, top_tags }
}

/// 把书库 / 下载记录当种子、候选书当待打分，合成一张图做传播。
pub fn score_candidates(seeds: &[GraphBook], candidates: &[GraphBook]) -> GraphResult {
    let mut books: Vec<GraphBook> = Vec::with_capacity(seeds.len() + candidates.len());
    books.extend(seeds.iter().cloned());
    books.extend(candidates.iter().cloned());
    propagate(&books)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(key: &str, title: &str, author: &str, weight: f64) -> GraphBook {
        GraphBook {
            key: key.to_string(),
            title: title.to_string(),
            author: author.to_string(),
            category: String::new(),
            weight,
        }
    }

    #[test]
    fn no_seeds_returns_empty() {
        let candidates = vec![book("c1", "三体", "刘慈欣", 0.0)];
        let result = propagate(&candidates);
        assert!(result.scores.is_empty());
        assert!(result.top_tags.is_empty());
    }

    #[test]
    fn same_author_scores_higher_than_unrelated() {
        let seeds = vec![book("seed", "三体", "刘慈欣", 1.0)];
        let candidates = vec![
            book("same-author", "球状闪电", "刘慈欣", 0.0),
            book("unrelated", "活着", "余华", 0.0),
        ];
        let result = score_candidates(&seeds, &candidates);
        let same = result.scores.get("same-author").copied().unwrap_or(0.0);
        let other = result.scores.get("unrelated").copied().unwrap_or(0.0);
        assert!(
            same > other,
            "同作者应更高：same={same} other={other} {:?}",
            result.scores
        );
        assert!((same - 1.0).abs() < 1e-9, "最高的候选归一为 1：{same}");
    }

    #[test]
    fn rare_tag_beats_common_tag() {
        let seeds = vec![book("seed", "盗墓笔记", "南派三叔", 1.0)];
        // 热门标签：很多候选都带「悬疑」；冷门标签：只有同作者那本带「盗墓」。
        let mut candidates = vec![book("same", "沙海", "南派三叔", 0.0)];
        for i in 0..30 {
            candidates.push(book(&format!("crowd-{i}"), &format!("悬疑小说{i}"), &format!("作者{i}"), 0.0));
        }
        let result = score_candidates(&seeds, &candidates);
        let same = result.scores.get("same").copied().unwrap_or(0.0);
        let crowd = result
            .scores
            .get("crowd-0")
            .copied()
            .unwrap_or(0.0);
        assert!(same > crowd, "冷门特征（同作者/同题材）应更高：{same} vs {crowd}");
    }

    #[test]
    fn top_tags_come_from_seed_tags() {
        let seeds = vec![book("seed", "盗墓笔记", "南派三叔", 1.0)];
        let candidates = vec![book("c", "鬼吹灯", "天下霸唱", 0.0)];
        let result = score_candidates(&seeds, &candidates);
        assert!(!result.top_tags.is_empty(), "应能从种子书算出题材标签");
        assert!(
            result.top_tags.iter().any(|t| t.contains("盗墓") || t.contains("悬疑")),
            "top_tags 应包含种子书的题材：{:?}",
            result.top_tags
        );
    }
}
