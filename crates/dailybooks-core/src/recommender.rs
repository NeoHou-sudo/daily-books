//! 每日书单推荐：候选构建、配额分配、历史轮换、口味打分与落库。
//!
//! 本文件逐条移植 `backend/app/services/recommender.py`：
//! - 线上候选：Z-Recommend（zrec）、中文热门搜索（zhot）、定向搜索缓存（zsearch）；
//! - 豆瓣候选：榜单/标签页解析、合并、评分/热度/新鲜度/上榜时长加权；
//! - 配额：偏好家族权重 × 反馈偏置的最大余数法 + 探索位；豆瓣最多 30% 且不补男频；
//! - 打分：候选基础分 + 口味 Thompson 采样 + 综合分加分 + 历史轮换惩罚（下限 60%）；
//! - 入口：`generate / today_booklist / reshuffle / refill / history`。
//!
//! 核心库不碰网络：`generate` 全程只读本地库/快照/缓存；定向搜索只有在显式传入
//! `searcher` 且 `allow_network = true` 时才会调用（测试或预热用）。

use crate::model::{
    Book, BookSeed, Booklist, BuyLink, Candidate, DoubanItem, LibrarySeedRow, RatingItem,
};
use crate::taxonomy::{
    COLLECTION_AUTHORS, DOUBAN_MIN_RATING, DOUBAN_MIN_VOTES, FAMILY_ORDER, INTEREST_WEIGHTS,
};
use crate::{catalog, config, feedback, ratings, tags, taste, taste_graph, taxonomy};
use chrono::{Datelike, Local, NaiveDate};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------------ 常量

/// 豆瓣是无个性化的大众榜单：最多占 ceil(count*0.3) 个坑，且只补个性化来源供不上的方向。
pub const DOUBAN_SHARE: f64 = 0.3;
/// 轮换惩罚不得让一本书掉到原始分的 60% 以下。
pub const RECENCY_FLOOR: f64 = 0.6;
/// 反馈把某方向权重压到 60% 以下时，它不再参与「余数抢位」。
pub const REMAINDER_BIAS_MIN: f64 = 0.6;
pub const COUNT_MIN: i64 = 1;
pub const COUNT_MAX: i64 = 50;

/// 每次生成最多搜几个词：Z-Library 搜索慢，必须限量。
pub const SEARCH_MAX_QUERIES: usize = 6;
/// 图传播分对候选分的权重（v3.8 AC9）：最终分 = 原分 × (1 - w + w × 图分)。
pub const GRAPH_WEIGHT: f64 = 0.45;
/// 同页多样性上限（v3.8 AC9）：同一细分类型最多 2 本。
pub const MAX_PER_SUBCATEGORY: i64 = 2;
/// 同页多样性上限（v3.8 AC9）：同一作者最多 1 本。
pub const MAX_PER_AUTHOR: i64 = 1;
/// 搜索结果缓存可跨天复用：7 天内都算有效。
pub const SEARCH_CACHE_DAYS: i64 = 7;
/// 搜索结果的评分门槛（与中文热门搜索一致）。
pub const SEARCH_MIN_RATING: f64 = 4.5;
/// 候选池 = 需要本数 × 3，供「换一批」和「踩完补位」使用。
pub const POOL_FACTOR: usize = 3;
/// 口味分在最终排序里的影响力。
pub const TASTE_WEIGHT: f64 = 0.8;
/// 用户自评分的权重（v3.10 AC5）：4–5 星加权、0–2 星降权。
pub const USER_RATING_WEIGHT: f64 = 0.25;
/// 综合分作为加分项：`score * (1 + COMPOSITE_BONUS * composite/10)`。
pub const COMPOSITE_BONUS: f64 = 0.3;
/// 历史轮换保留天数。
pub const HISTORY_KEEP_DAYS: i64 = 45;

/// 定向搜索：关键词按偏好家族分组（与 Python `SEARCH_GENRES` 一致）。
fn search_genres(family: &str) -> &'static [&'static str] {
    match family {
        "webnovel" => &[
            "无限流",
            "玄幻",
            "都市",
            "重生",
            "系统流",
            "高武",
            "仙侠",
            "无限游戏",
            "诸天",
            "热血",
            "官场",
        ],
        "suspense" => &["盗墓", "悬疑", "克苏鲁"],
        "psychology" => &["心理学"],
        "history" => &["历史"],
        "literature" => &["文学"],
        "scifi" => &["科幻"],
        _ => &[],
    }
}

fn source_label(source: &str) -> &'static str {
    match source {
        "zhot" => "Z-Library 热门",
        "zrec" => "Z-Library 推荐",
        // v3.10 AC6-a4：搜索卡片的来源写全称，不再靠前端拼搜索词。
        "zsearch" => "Z-Library 搜索",
        "douban" => "豆瓣热榜",
        _ => "",
    }
}

// ------------------------------------------------------------------ 小工具

fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

fn clamp01(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn today_string() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn current_year_now() -> i32 {
    Local::now().year()
}

fn resolve_day(day: &str) -> String {
    let trimmed = day.trim();
    if trimmed.is_empty() {
        today_string()
    } else {
        trimmed.to_string()
    }
}

/// `BuildOptions.count == 0` 视为未设置，沿用设置里的默认本数 10。
fn target_count(count: usize) -> usize {
    if count == 0 {
        10
    } else {
        count.clamp(COUNT_MIN as usize, COUNT_MAX as usize)
    }
}

fn family_rank(family: &str) -> usize {
    FAMILY_ORDER
        .iter()
        .position(|f| *f == family)
        .unwrap_or(usize::MAX)
}

fn cand_family(item: &Candidate) -> &str {
    if item.family.is_empty() {
        "other"
    } else {
        item.family.as_str()
    }
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                "False".to_string()
            }
        }
        Some(other) => other.to_string(),
    }
}

fn clean_value_text(value: Option<&Value>) -> String {
    taxonomy::clean_text(&value_text(value))
}

fn value_f64(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(0.0),
        Some(Value::Bool(b)) => {
            if *b {
                1.0
            } else {
                0.0
            }
        }
        _ => 0.0,
    }
}

fn value_i64(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .unwrap_or(0),
        Some(Value::String(s)) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f.trunc() as i64))
            .unwrap_or(0),
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn value_u64(value: Option<&Value>) -> u64 {
    let n = value_i64(value);
    if n > 0 {
        n as u64
    } else {
        0
    }
}

fn hash_seed(parts: &[&str]) -> u64 {
    let mut hasher = Sha256::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            hasher.update(b"|");
        }
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(bytes)
}

fn dedupe_preserving_order<I: IntoIterator<Item = String>>(items: I) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

// ------------------------------------------------------------------ 已拥有判定

/// 书库 + 下载历史里已有的书（core_key 归一化）。
pub fn owned_keys(library: &[BookSeed], downloads: &[BookSeed]) -> HashSet<String> {
    let mut keys: HashSet<String> = HashSet::new();
    for item in library.iter().chain(downloads.iter()) {
        let title = item.title.as_str();
        let key = taxonomy::core_key(title);
        if !key.is_empty() {
            keys.insert(key);
        }
        // 「毛泽东选集（1-7卷…）」这类套装的不同写法：再按冒号前的主名收一次。
        let cleaned = taxonomy::clean_text(title);
        let root_raw = cleaned
            .split(|c| c == ':' || c == '：')
            .next()
            .unwrap_or("");
        let root_key = taxonomy::core_key(root_raw);
        if root_key.chars().count() >= 3 {
            keys.insert(root_key);
        }
    }
    keys
}

/// 判断一本书是否已在书库里（v3.10 AC6-M4：归一化键**整词相等**）。
///
/// 之前用子串包含（`other.contains(key) || key.contains(other)`），书库里有
/// 「活着的人」就会把「活着」误杀。现在只比 `core_key` 整词：同书不同版本仍然
/// 靠 `core_key` 的括号 / 冒号 / 卷号归一化合并，不会再误杀别的书。
pub fn is_owned(title: &str, owned: &HashSet<String>) -> bool {
    let key = taxonomy::core_key(title);
    if key.is_empty() {
        return true;
    }
    owned.contains(&key)
}

/// 用户点过「不感兴趣」的书：任何来源都要剔除。
pub fn _rejected(item: &Candidate, excluded: &HashSet<String>) -> bool {
    !excluded.is_empty() && excluded.contains(item.key.as_str())
}

// ------------------------------------------------------------------ 候选池：Z-Library

/// 从快照里构造 (Z-推荐, Z-热门) 两池候选。
///
/// 纯函数，不读写数据库；`library` / `downloads` 用于排除已拥有的书，
/// `excluded` 是用户点过「不感兴趣」的 core_key 集合。
pub fn build_online_candidates(
    library: &[BookSeed],
    zrecommend: &[Value],
    hot_queries: &BTreeMap<String, Vec<Value>>,
    downloads: &[BookSeed],
    owned: Option<&HashSet<String>>,
    excluded: &HashSet<String>,
    hide_adult: bool,
) -> (Vec<Candidate>, Vec<Candidate>) {
    let computed_owned: HashSet<String> = if owned.is_some() {
        HashSet::new()
    } else {
        owned_keys(library, downloads)
    };
    let owned = owned.unwrap_or(&computed_owned);

    // ---- Z-Recommend ----
    let mut zrec: Vec<Candidate> = Vec::new();
    let mut seen_rec: HashSet<String> = HashSet::new();
    for (rank, item) in zrecommend.iter().enumerate() {
        let raw_title = clean_value_text(item.get("title"));
        if raw_title.is_empty() || (hide_adult && taxonomy::is_adult_title(&raw_title)) {
            continue;
        }
        if is_owned(&raw_title, owned) || taxonomy::is_big_box(&raw_title) {
            continue;
        }
        let key = taxonomy::core_key(&raw_title);
        if key.is_empty() || seen_rec.contains(&key) {
            continue;
        }
        if excluded.contains(&key) {
            continue;
        }
        let cat = taxonomy::primary_category(&taxonomy::category_title(&raw_title));
        if cat == "其他" {
            continue;
        }
        seen_rec.insert(key.clone());
        let title = taxonomy::display_title(&raw_title);
        let cleaned_author = taxonomy::clean_author(&value_text(item.get("author")));
        let author = if cleaned_author.is_empty() {
            taxonomy::author_hint(&title).unwrap_or("").to_string()
        } else {
            cleaned_author
        };
        let score = 3.0 + 2.1 * taxonomy::family_weight(&cat);
        let note = format!("Z-Recommend 按账号口味算出的新书；对口方向：{cat}");
        let family = taxonomy::family_of(&cat);
        zrec.push(Candidate {
            title,
            raw_title,
            author,
            source: "zrec".to_string(),
            source_label: source_label("zrec").to_string(),
            category: cat,
            family,
            score: round3(score),
            key,
            rec_rank: rank as i64,
            rating: 0.0,
            votes: 0,
            url: String::new(),
            note,
            ..Default::default()
        });
    }

    // ---- 中文热门搜索（zhot） ----
    let known_authors: HashSet<String> = zrecommend
        .iter()
        .map(|item| taxonomy::clean_author(&value_text(item.get("author"))))
        .filter(|name| !name.is_empty())
        .collect();

    let mut zhot: Vec<Candidate> = Vec::new();
    let mut seen_hot: HashSet<String> = HashSet::new();
    // v3.10 AC6-a4：搜索词的「家族标签」不再拼进来源名（`Z-热门·玄幻` 会把搜索词
    // 当书名来源展示），所以这里只取 query 与允许的分类，标签不用。
    for (query, allowed, _label) in taxonomy::hot_query_plan(hot_queries) {
        let Some(items) = hot_queries.get(&query) else {
            continue;
        };
        for (index, item) in items.iter().enumerate() {
            let raw_rank = (index + 1) as i64;
            if raw_rank > 10 {
                break;
            }
            let raw_title = clean_value_text(item.get("title"));
            let title = taxonomy::display_title(&raw_title);
            if title.is_empty() || (hide_adult && taxonomy::is_adult_title(&raw_title)) {
                continue;
            }
            let language = value_text(item.get("language")).to_lowercase();
            if !matches!(language.as_str(), "chinese" | "zh" | "中文") {
                continue;
            }
            let rating = value_f64(item.get("rating"));
            if rating < 4.5 {
                continue;
            }
            if is_owned(&raw_title, owned)
                || taxonomy::is_hot_banned(&title)
                || taxonomy::is_bait_title(&title)
                || title.chars().count() > 38
            {
                continue;
            }
            let mut author = taxonomy::clean_author(&value_text(item.get("author")));
            if !author.is_empty() && COLLECTION_AUTHORS.iter().any(|name| author.contains(name)) {
                continue;
            }
            let cat = taxonomy::primary_category(&taxonomy::category_title(&raw_title));
            if !allowed.iter().any(|allowed_cat| allowed_cat == &cat) {
                continue;
            }
            let key = taxonomy::core_key(&raw_title);
            if key.is_empty() || seen_hot.contains(&key) || seen_rec.contains(&key) {
                continue;
            }
            if excluded.contains(&key) {
                continue;
            }
            seen_hot.insert(key.clone());
            if author.is_empty() {
                author = taxonomy::author_hint(&title).unwrap_or("").to_string();
            }
            let rank_bonus = (0.45 - 0.025 * (raw_rank as f64 - 1.0)).max(0.0);
            let author_bonus = if !author.is_empty() && known_authors.contains(&author) {
                0.08
            } else {
                0.0
            };
            let score = 3.3
                + 2.1 * taxonomy::family_weight(&cat)
                + rank_bonus
                + (if rating >= 4.9 { 0.15 } else { 0.0 })
                + author_bonus;
            let note = format!(
                "Z-Library 搜索「{}」按热度排第 {}；对口方向：{}",
                query, raw_rank, cat
            );
            // v3.10 AC6-a4：来源只写「Z-Library 热门」，搜索词 / 热度排名收进 `why`
            // （之前 `Z-热门·{query}` 会把搜索词当书名来源展示）。
            let why = format!("Z-Library 搜索「{}」按热度排第 {}", query, raw_rank);
            let family = taxonomy::family_of(&cat);
            zhot.push(Candidate {
                title,
                raw_title,
                author,
                source: "zhot".to_string(),
                source_label: source_label("zhot").to_string(),
                category: cat,
                family,
                score: round3(score),
                key,
                rec_rank: raw_rank,
                rating,
                votes: 0,
                url: String::new(),
                note,
                why,
                ..Default::default()
            });
        }
    }

    // 同一本书可能在多个搜索词下出现，保留更高分的版本。
    let mut deduped: Vec<Candidate> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for item in zhot {
        if let Some(&idx) = positions.get(&item.key) {
            if item.score > deduped[idx].score {
                deduped[idx] = item;
            }
        } else {
            positions.insert(item.key.clone(), deduped.len());
            deduped.push(item);
        }
    }
    deduped.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(a.rec_rank.cmp(&b.rec_rank))
            .then(a.title.cmp(&b.title))
    });

    (zrec, deduped)
}

// ------------------------------------------------------------------ 定向搜索（补充供给）

/// Z-Recommend 的种子数上限（`/papi/book/recommended/mosaic/30` 一次收 30 个左右）。
pub const ZREC_SEED_MAX: usize = 30;

/// 从书库里挑 Z-Recommend 的种子书 id（v3.5 AC1）。
///
/// 书库里的书都是用户主动挑过的：拿它们的 `book_id` 当种子，Z-Recommend 才会
/// 按「你的口味」算书，而不是按匿名首页算。按「家族权重 → 评分」取最多
/// [`ZREC_SEED_MAX`] 个；`book_id` 为空的行跳过（不编造 id）。
pub fn library_seed_ids(rows: &[LibrarySeedRow]) -> Vec<String> {
    let mut rows: Vec<&LibrarySeedRow> = rows.iter().filter(|row| !row.book_id.trim().is_empty()).collect();
    // 有中文书就用中文书当种子（Z-Recommend 会照着种子出推荐，英文种子会带出一堆英文书）。
    let chinese: Vec<&LibrarySeedRow> = rows
        .iter()
        .copied()
        .filter(|row| row.title.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)))
        .collect();
    if !chinese.is_empty() {
        rows = chinese;
    }
    let weight_of = |title: &str| -> f64 {
        taxonomy::family_weight(&taxonomy::primary_category(&taxonomy::category_title(title)))
    };
    rows.sort_by(|a, b| {
        let weight_a = weight_of(&a.title);
        let weight_b = weight_of(&b.title);
        weight_b
            .total_cmp(&weight_a)
            .then(b.rating.total_cmp(&a.rating))
            .then(a.title.cmp(&b.title))
    });
    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for row in rows {
        if out.len() >= ZREC_SEED_MAX {
            break;
        }
        let id = row.book_id.trim().to_string();
        if !id.is_empty() && seen.insert(id.clone()) {
            out.push(id);
        }
    }
    out
}

/// 按书库口味派生搜索词：先补缺口最大的方向，再补书库高频作者。
///
/// `wanted_families` 是「个性化来源供不上」的家族（按缺口降序）；为空时按书库占比。
pub fn search_keywords(
    library_titles: &[String],
    liked_authors: &HashSet<String>,
    wanted_families: &[String],
    limit: usize,
) -> Vec<String> {
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut first_seen_order: Vec<String> = Vec::new();
    for title in library_titles {
        let family = taxonomy::family_of(&taxonomy::primary_category(&taxonomy::category_title(
            title,
        )));
        if !counts.contains_key(&family) {
            counts.insert(family.clone(), 0);
            first_seen_order.push(family.clone());
        }
        if let Some(count) = counts.get_mut(&family) {
            *count += 1;
        }
    }
    let mut sorted_counts: Vec<(String, i64)> = first_seen_order
        .into_iter()
        .map(|family| {
            let count = counts.get(&family).copied().unwrap_or(0);
            (family, count)
        })
        .collect();
    sorted_counts.sort_by(|a, b| b.1.cmp(&a.1));

    let mut families: Vec<String> = wanted_families.to_vec();
    for (family, _) in sorted_counts {
        if FAMILY_ORDER.contains(&family.as_str()) && !families.contains(&family) {
            families.push(family);
        }
    }

    let pools: Vec<&'static [&'static str]> = families.iter().map(|f| search_genres(f)).collect();
    // 轮询各家族，保证覆盖广度：每个方向先出一个词，再出第二个。
    let depth = pools.iter().map(|pool| pool.len()).max().unwrap_or(0);
    let mut words: Vec<String> = Vec::new();
    for index in 0..depth {
        for pool in &pools {
            if index < pool.len() {
                words.push(pool[index].to_string());
            }
        }
    }
    if !liked_authors.is_empty() {
        let mut authors: Vec<String> = liked_authors.iter().cloned().collect();
        authors.sort();
        words.extend(authors);
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for word in words {
        if !word.is_empty() && seen.insert(word.clone()) {
            out.push(word);
        }
    }
    out.truncate(limit.max(1));
    out
}

/// 按多维口味派生搜索词（v3.8 AC9）。
///
/// 顺序：① 图传播分最高的题材标签（来自书库 / 下载记录里的书）；
/// ② 旧的缺口 / 家族方向词（[`search_keywords`]，家族从书库标题自算）；
/// ③ 书库高频作者。书库和下载记录都没有书时退回旧逻辑（冷启动）。
///
/// v3.10 AC6：删掉了 `wanted_families` 参数 —— 两处调用（`zlib_sync` 与
/// `build_with_pool`）都传 `&[]`，是死参数；家族方向词本来就由 `search_keywords`
/// 从书库标题算出来。
pub fn taste_search_keywords(
    conn: &Connection,
    library_titles: &[String],
    liked_authors: &HashSet<String>,
    limit: usize,
) -> Vec<String> {
    let limit = limit.max(1);
    let mut words: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |word: &str, words: &mut Vec<String>, seen: &mut HashSet<String>| {
        let trimmed = word.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            words.push(trimmed.to_string());
        }
    };
    let library = catalog::library_rows(conn).unwrap_or_default();
    let downloads = catalog::snapshot_downloads(conn).unwrap_or_default();
    let mut seed_keys: HashSet<String> = HashSet::new();
    let mut seeds: Vec<taste_graph::GraphBook> = Vec::new();
    for (rows, weight) in [(&library, 1.0), (&downloads, 0.8)] {
        for row in rows {
            let key = taxonomy::core_key(&row.title);
            if key.is_empty() || !seed_keys.insert(key.clone()) {
                continue;
            }
            seeds.push(taste_graph::GraphBook {
                key,
                title: row.title.clone(),
                author: row.author.clone(),
                category: String::new(),
                weight,
            });
        }
    }
    if !seeds.is_empty() {
        let graph = taste_graph::propagate(&seeds);
        for tag in &graph.top_tags {
            push(tag, &mut words, &mut seen);
        }
    }
    for word in search_keywords(library_titles, liked_authors, &[], limit * 2) {
        push(&word, &mut words, &mut seen);
    }
    words.truncate(limit);
    words
}

/// 把图传播分乘进候选的当前分（书库 + 下载记录当种子）。
fn apply_graph_scores(
    library: &[BookSeed],
    downloads: &[BookSeed],
    personalized: &mut [Candidate],
    douban: &mut [Candidate],
) {
    let mut seed_keys: HashSet<String> = HashSet::new();
    let mut seeds: Vec<taste_graph::GraphBook> = Vec::new();
    for (rows, weight) in [(library, 1.0), (downloads, 0.8)] {
        for row in rows {
            let key = taxonomy::core_key(&row.title);
            if key.is_empty() || !seed_keys.insert(key.clone()) {
                continue;
            }
            seeds.push(taste_graph::GraphBook {
                key,
                title: row.title.clone(),
                author: row.author.clone(),
                category: String::new(),
                weight,
            });
        }
    }
    if seeds.is_empty() {
        return;
    }
    let mut candidates: Vec<taste_graph::GraphBook> = Vec::new();
    for item in personalized.iter().chain(douban.iter()) {
        if item.key.is_empty() {
            continue;
        }
        candidates.push(taste_graph::GraphBook {
            key: item.key.clone(),
            title: item.title.clone(),
            author: item.author.clone(),
            category: item.category.clone(),
            weight: 0.0,
        });
    }
    let graph = taste_graph::score_candidates(&seeds, &candidates);
    if graph.scores.is_empty() {
        return;
    }
    for item in personalized.iter_mut().chain(douban.iter_mut()) {
        if let Some(score) = graph.scores.get(&item.key) {
            let factor = 1.0 - GRAPH_WEIGHT + GRAPH_WEIGHT * score;
            item.score = round3(item.score * factor);
        }
    }
}

/// v3.10 AC5：从书库读「明确打过分」的书 → `core_key -> 0~5 整数星`。
///
/// 只收 `rating_set = 1` 的行：从未打过分的不进表（按未评分处理）。
/// 老库没有这两列时查询失败，返回空表 —— 评分功能缺列不阻塞推荐。
fn store_user_ratings(conn: &Connection) -> HashMap<String, f64> {
    let mut stmt = match conn.prepare(
        "SELECT title, user_rating FROM bookshelf WHERE rating_set = 1",
    ) {
        Ok(s) => s,
        Err(_) => return HashMap::new(),
    };
    let rows = match stmt.query_map([], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
    }) {
        Ok(rows) => rows,
        Err(_) => return HashMap::new(),
    };
    let mut out = HashMap::new();
    for row in rows {
        let (title, rating) = match row {
            Ok(v) => v,
            Err(_) => continue,
        };
        let key = taxonomy::core_key(&title);
        if !key.is_empty() {
            out.insert(key, rating);
        }
    }
    out
}

/// v3.10 AC5：用户自评分的推荐权重（0–5 整数星）。
///
/// 4–5 星加权（好书值得再推同类的邻居），0–2 星降权（「我已经给了零分还推给我」
/// 最烦），1–3 星中性。`0.0` 表示不加权也不降权 —— 调用方只对「明确打过」的书调用，
/// 「未评分」的书根本不会出现在这里。
pub fn user_rating_factor(user_rating: f64) -> f64 {
    match user_rating.round() as i64 {
        4 | 5 => 1.0 + USER_RATING_WEIGHT,
        0 | 1 | 2 => 1.0 - USER_RATING_WEIGHT,
        _ => 1.0,
    }
}

/// v3.10 AC5：把用户自评分乘进候选分（只影响排序，不改口味模型）。
///
/// [ratings] 是 `core_key -> 0~5 整数星`，**只含明确打过分的书**（`rating_set = 1`）；
/// 未评分的书不在表里 → 系数 1.0，既不加权也不降权。
pub fn apply_user_ratings(
    ratings: &HashMap<String, f64>,
    personalized: &mut [Candidate],
    douban: &mut [Candidate],
) {
    if ratings.is_empty() {
        return;
    }
    for item in personalized.iter_mut().chain(douban.iter_mut()) {
        if item.key.is_empty() {
            continue;
        }
        if let Some(rating) = ratings.get(&item.key) {
            item.score = round3(item.score * user_rating_factor(*rating));
        }
    }
}

fn search_cache_get(conn: &Connection, keyword: &str) -> Option<Vec<Value>> {
    let row: Option<(String, f64)> = conn
        .query_row(
            "SELECT payload, created_at FROM search_cache WHERE keyword = ?1 \
             ORDER BY created_at DESC LIMIT 1",
            params![keyword],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let (payload, created_at) = row?;
    if now_secs() - created_at > SEARCH_CACHE_DAYS as f64 * 86400.0 {
        return None;
    }
    // 解析失败与「搜过但没结果」一致返回空列表。
    match serde_json::from_str::<Value>(&payload) {
        Ok(Value::Array(cards)) => Some(cards),
        _ => Some(Vec::new()),
    }
}

fn search_cache_put(conn: &Connection, keyword: &str, day: &str, cards: &[Value]) {
    let payload = serde_json::to_string(cards).unwrap_or_else(|_| "[]".to_string());
    let _ = conn.execute(
        "INSERT INTO search_cache(keyword, day, payload, created_at) VALUES(?1,?2,?3,?4) \
         ON CONFLICT(keyword, day) DO UPDATE SET payload = excluded.payload, \
         created_at = excluded.created_at",
        params![keyword, day, payload, now_secs()],
    );
}

/// 预热的搜索缓存读取（v3.5 AC1/AC2：推荐流只读缓存，同步阶段负责写）。
pub fn search_cache_read(conn: &Connection, keyword: &str) -> Option<Vec<Value>> {
    search_cache_get(conn, keyword)
}

/// 同步阶段预热搜索缓存：逐个关键词调 `search` 并写进 `search_cache`。
///
/// 缓存里已有该词（未过期）就跳过，不重复联网；`search`  panic 不影响后续词。
/// 返回真正联网抓了几次。
pub fn preheat_search_cache(
    conn: &Connection,
    keywords: &[String],
    day: &str,
    search: &dyn Fn(&str) -> Vec<Value>,
) -> usize {
    let day_resolved = resolve_day(day);
    let mut fetched = 0usize;
    for keyword in keywords {
        if keyword.trim().is_empty() {
            continue;
        }
        if search_cache_get(conn, keyword).is_some() {
            continue;
        }
        let fetched_cards = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| search(keyword)))
            .unwrap_or_default();
        search_cache_put(conn, keyword, &day_resolved, &fetched_cards);
        fetched += 1;
    }
    fetched
}

/// 读某一天缓存里的搜索卡片（推荐流「全本」栏目用，只读不联网）。
pub fn search_cache_cards(conn: &Connection, keywords: &[&str]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for keyword in keywords {
        for card in search_cache_get(conn, keyword).unwrap_or_default() {
            let key = taxonomy::core_key(clean_value_text(card.get("title")).as_str());
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            out.push(card);
        }
    }
    out
}

/// 定向搜索结果 -> 候选（来源 zsearch）。
///
/// 默认只读缓存（`allow_network = false`）。需要补供给时由调用方显式传入 `searcher`
/// 并置 `allow_network = true`；单个词失败只跳过该词。
#[allow(clippy::too_many_arguments)]
pub fn build_search_candidates(
    conn: &Connection,
    keywords: &[String],
    owned: &HashSet<String>,
    excluded: &HashSet<String>,
    known_keys: &mut HashSet<String>,
    day: &str,
    allow_network: bool,
    searcher: Option<&dyn Fn(&str) -> Vec<Value>>,
    hide_adult: bool,
) -> Vec<Candidate> {
    let day_resolved = resolve_day(day);
    let mut out: Vec<Candidate> = Vec::new();
    for keyword in keywords {
        let mut cards = search_cache_get(conn, keyword);
        if cards.is_none() {
            if !allow_network {
                continue; // 缓存里没有就跳过，不在这里起浏览器搜
            }
            let Some(search) = searcher else {
                continue;
            };
            let fetched =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| search(keyword)))
                    .unwrap_or_default();
            search_cache_put(conn, keyword, &day_resolved, &fetched);
            cards = Some(fetched);
        }
        let cards = cards.unwrap_or_default();
        for (index, card) in cards.iter().enumerate() {
            let rank = (index + 1) as i64;
            if let Some(item) =
                card_to_candidate(card, keyword, rank, owned, excluded, known_keys, hide_adult)
            {
                known_keys.insert(item.key.clone());
                out.push(item);
            }
        }
    }
    out
}

/// 书名里括号中的类型标签：`万有引力[无限流]` → `无限流`，`左右班子(官场小说)` → `官场小说`。
fn bracket_type_tags(title: &str) -> Vec<String> {
    static BRACKET_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"[（(\[【]([^）)\]】]{1,20})[）)\]】]").unwrap());
    BRACKET_RE
        .captures_iter(title)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str().trim().to_string()))
        .filter(|tag| !tag.is_empty())
        .collect()
}

fn card_to_candidate(
    card: &Value,
    keyword: &str,
    rank: i64,
    owned: &HashSet<String>,
    excluded: &HashSet<String>,
    known_keys: &HashSet<String>,
    hide_adult: bool,
) -> Option<Candidate> {
    if !card.is_object() {
        return None;
    }
    let raw_title = clean_value_text(card.get("title"));
    let title = taxonomy::display_title(&raw_title);
    if title.is_empty() || (hide_adult && taxonomy::is_adult_title(&raw_title)) {
        return None;
    }
    let language = value_text(card.get("language")).to_lowercase();
    if !matches!(language.as_str(), "chinese" | "zh" | "中文" | "") {
        return None;
    }
    let rating = value_f64(card.get("rating"));
    if rating < SEARCH_MIN_RATING {
        return None;
    }
    if is_owned(&raw_title, owned)
        || taxonomy::is_hot_banned(&title)
        || taxonomy::is_bait_title(&title)
        || taxonomy::is_big_box(&title)
    {
        return None;
    }
    if title.chars().count() > 38 {
        return None;
    }
    let author = taxonomy::clean_author(&value_text(card.get("author")));
    if !author.is_empty() && COLLECTION_AUTHORS.iter().any(|name| author.contains(name)) {
        return None;
    }
    let key = taxonomy::core_key(&raw_title);
    if key.is_empty() || excluded.contains(&key) || known_keys.contains(&key) {
        return None;
    }
    let mut cat = taxonomy::primary_category(&taxonomy::category_title(&raw_title));
    // 主标题看不出类型时（例如「万有引力[无限流]」「左右班子(官场小说)」这种
    // 类型写在括号里的 Z-搜索标题），再看括号里的类型标签；仍看不出就丢掉。
    if cat == "其他" {
        for tag in bracket_type_tags(&raw_title) {
            let by_tag = taxonomy::primary_category(&tag);
            if by_tag != "其他" {
                cat = by_tag;
                break;
            }
        }
    }
    let family = taxonomy::family_of(&cat);
    if cat == "其他" || family == "other" {
        return None;
    }
    let score = 3.2
        + 2.1 * taxonomy::family_weight(&cat)
        + (0.3 - 0.02 * (rank as f64 - 1.0)).max(0.0)
        + (if rating >= 4.9 { 0.15 } else { 0.0 });
    let note = format!(
        "Z-Library 搜索「{}」第 {} 条；对口方向：{}",
        keyword, rank, cat
    );
    // v3.10 AC6-a4：`source_label` 只放来源名，不再带搜索词 —— 之前是
    // 「Z-搜索·斗破苍穹」，前端把搜索词当书名来源展示，用户读成「这本书叫『玄幻·斗破苍穹』」。
    // 搜索词 / 排名收进 `why`（推荐理由区），来源展示区保持干净。
    let why = format!("Z-Library 搜索「{}」第 {} 条", keyword, rank);
    Some(Candidate {
        title,
        raw_title,
        author,
        source: "zsearch".to_string(),
        source_label: source_label("zsearch").to_string(),
        category: cat,
        family,
        score: round3(score),
        key,
        rec_rank: rank,
        rating,
        votes: 0,
        url: String::new(),
        note,
        why,
        ..Default::default()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct WarmResult {
    pub searched: usize,
    pub cached: usize,
}

/// **显式**预热定向搜索缓存（会调用 `searcher`，慢）。
///
/// 只应该由后台任务/CLI 调用，不在书单生成热路径里。
pub fn warm_search_cache(
    conn: &Connection,
    keywords: &[String],
    day: Option<&str>,
    limit: usize,
    searcher: Option<&dyn Fn(&str) -> Vec<Value>>,
) -> WarmResult {
    let day_resolved = resolve_day(day.unwrap_or(""));
    let mut result = WarmResult::default();
    for keyword in keywords.iter().filter(|k| !k.is_empty()).take(limit.max(1)) {
        if search_cache_get(conn, keyword).is_some() {
            result.cached += 1;
            continue;
        }
        let fetched = match searcher {
            Some(search) => {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| search(keyword)))
                    .unwrap_or_default()
            }
            None => Vec::new(),
        };
        search_cache_put(conn, keyword, &day_resolved, &fetched);
        result.searched += 1;
    }
    result
}

// ------------------------------------------------------------------ 候选池：豆瓣

static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static CHART_TITLE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<h2 class="clearfix">\s*<a[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap()
});
static CHART_ABSTRACT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)<p class="subject-abstract color-gray">(.*?)</p>"#).unwrap()
});
static CHART_RATING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"<span class="font-small fleft">\s*([\d.]+)\s*</span>"#).unwrap()
});
static TAG_TITLE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<h2>\s*<a href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap());
static TAG_PUB_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<div class="pub">(.*?)</div>"#).unwrap());
static TAG_RATING_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<span class="rating_nums">\s*([\d.]+)\s*</span>"#).unwrap());
static VOTES_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\((\d+)人评价\)").unwrap());
static DOUBAN_TAG_SPAN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)<span class="tag">(.*?)</span>"#).unwrap());
static DOUBAN_IMG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"<img[^>]+src="(https://img[^"]+?\.jpg)""#).unwrap());
static STREAK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^连续上榜(\d+)个月").unwrap());
static TITLE_SPLIT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s:\s").unwrap());
static PUB_YEAR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(19[5-9]\d|20[0-4]\d)").unwrap());
static AUTHOR_BAD_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(出版社|出版|ISBN|\d{4}|元|平装|精装)").unwrap());
static LLM_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(\d{1,2})\s*[.、．)]\s*(.+?)\s*$").unwrap());

fn strip_tags(text: &str) -> String {
    TAG_RE.replace_all(text, "").into_owned()
}

fn strip_tags_with_space(text: &str) -> String {
    TAG_RE.replace_all(text, " ").into_owned()
}

/// 解析豆瓣「最受关注图书」榜单页。
pub fn parse_douban_chart(html: &str, section: &str) -> Vec<DoubanItem> {
    let mut items: Vec<DoubanItem> = Vec::new();
    for block in html.split(r#"<li class="media clearfix">"#).skip(1) {
        let Some(caps) = CHART_TITLE_RE.captures(block) else {
            continue;
        };
        let url = caps
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let raw_title_part = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let title = taxonomy::clean_text(&strip_tags(raw_title_part));
        let abstract_ = CHART_ABSTRACT_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .map(|m| taxonomy::clean_text(&strip_tags(m.as_str())))
            .unwrap_or_default();
        let rating = CHART_RATING_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(0.0);
        let votes = VOTES_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let mut tags: Vec<String> = Vec::new();
        let mut seen_tags: HashSet<String> = HashSet::new();
        let mut streak: i64 = 0;
        for raw in DOUBAN_TAG_SPAN_RE.captures_iter(block) {
            let raw_tag = raw.get(1).map(|m| m.as_str()).unwrap_or("");
            let tag = taxonomy::clean_text(&strip_tags(raw_tag));
            if let Some(m) = STREAK_RE.captures(&tag) {
                if let Ok(months) = m[1].parse::<i64>() {
                    if months > streak {
                        streak = months;
                    }
                }
            } else if !tag.is_empty() && seen_tags.insert(tag.clone()) {
                tags.push(tag);
            }
        }
        let cover = DOUBAN_IMG_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if !title.is_empty() {
            items.push(DoubanItem {
                title,
                cover,
                url,
                abstract_,
                rating,
                votes,
                tags,
                sections: vec![section.to_string()],
                streak,
                source: "douban".to_string(),
                ..Default::default()
            });
        }
    }
    items
}

/// 解析豆瓣标签页。
pub fn parse_douban_tag(html: &str, tag: &str) -> Vec<DoubanItem> {
    let mut items: Vec<DoubanItem> = Vec::new();
    for block in html.split(r#"<li class="subject-item">"#).skip(1) {
        let Some(caps) = TAG_TITLE_RE.captures(block) else {
            continue;
        };
        let url = caps
            .get(1)
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        let raw_title_part = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let cleaned = taxonomy::clean_text(&strip_tags_with_space(raw_title_part));
        let title = TITLE_SPLIT_RE
            .split(&cleaned)
            .next()
            .unwrap_or("")
            .trim()
            .to_string();
        let abstract_ = TAG_PUB_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .map(|m| taxonomy::clean_text(&strip_tags(m.as_str())))
            .unwrap_or_default();
        let rating = TAG_RATING_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<f64>().ok())
            .unwrap_or(0.0);
        let votes = VOTES_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .and_then(|m| m.as_str().parse::<u64>().ok())
            .unwrap_or(0);
        let cover = DOUBAN_IMG_RE
            .captures(block)
            .and_then(|caps| caps.get(1))
            .map(|m| m.as_str().to_string())
            .unwrap_or_default();
        if !title.is_empty() {
            items.push(DoubanItem {
                title,
                cover,
                url,
                abstract_,
                rating,
                votes,
                tags: vec![tag.to_string()],
                sections: vec![format!("标签·{tag}")],
                streak: 0,
                source: "douban".to_string(),
                ..Default::default()
            });
        }
    }
    items
}

/// 同一本书在多个栏目出现时合并成一条。
pub fn merge_douban_pool(pool: Vec<DoubanItem>) -> Vec<DoubanItem> {
    let mut merged: Vec<DoubanItem> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for item in pool {
        let key = taxonomy::core_key(&item.title);
        if key.is_empty() {
            continue;
        }
        match index.get(&key).copied() {
            None => {
                index.insert(key, merged.len());
                merged.push(item);
            }
            Some(pos) => {
                let current = &mut merged[pos];
                current.tags = dedupe_preserving_order(
                    current
                        .tags
                        .iter()
                        .cloned()
                        .chain(item.tags.iter().cloned()),
                );
                current.sections = dedupe_preserving_order(
                    current
                        .sections
                        .iter()
                        .cloned()
                        .chain(item.sections.iter().cloned()),
                );
                current.streak = current.streak.max(item.streak);
                current.votes = current.votes.max(item.votes);
                if item.rating > current.rating {
                    current.rating = item.rating;
                }
                if item.abstract_.chars().count() > current.abstract_.chars().count() {
                    current.abstract_ = item.abstract_;
                }
            }
        }
    }
    merged
}

fn douban_item_from_value(value: &Value) -> Option<DoubanItem> {
    let obj = value.as_object()?;
    let text = |key: &str| -> String {
        obj.get(key)
            .map(|v| value_text(Some(v)))
            .unwrap_or_default()
    };
    let list = |key: &str| -> Vec<String> {
        obj.get(key)
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().map(|item| value_text(Some(item))).collect())
            .unwrap_or_default()
    };
    Some(DoubanItem {
        title: text("title"),
        cover: text("cover"),
        url: text("url"),
        abstract_: text("abstract"),
        rating: value_f64(obj.get("rating")),
        votes: value_u64(obj.get("votes")),
        tags: list("tags"),
        sections: list("sections"),
        streak: value_i64(obj.get("streak")),
        source: text("source"),
        score: value_f64(obj.get("score")),
        label: text("label"),
        scale: value_f64(obj.get("scale")),
        raw: value_f64(obj.get("raw")),
    })
}

/// 从指定缓存文件读取豆瓣候选（文件不存在或解析失败返回空列表）。
fn load_douban_pool_from(path: &std::path::Path) -> Vec<DoubanItem> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    let Some(arr) = value.as_array() else {
        return Vec::new();
    };
    if arr.is_empty() {
        return Vec::new();
    }
    arr.iter().filter_map(douban_item_from_value).collect()
}

/// 取豆瓣候选（完全离线，只读本地缓存；文件不存在或解析失败返回空列表）。
pub fn load_douban_pool() -> Vec<DoubanItem> {
    load_douban_pool_from(&config::douban_cache_path())
}

/// 从豆瓣出版信息里取最晚的年份。
pub fn published_year(item: &DoubanItem) -> i32 {
    let mut best = 0;
    for mat in PUB_YEAR_RE.find_iter(&item.abstract_) {
        if let Ok(year) = mat.as_str().parse::<i32>() {
            if year > best {
                best = year;
            }
        }
    }
    best
}

/// 豆瓣条目没有单独作者字段，出版信息第一段就是作者。
pub fn douban_author(item: &DoubanItem) -> String {
    let first = item.abstract_.split('/').next().unwrap_or("").trim();
    if first.is_empty() {
        return String::new();
    }
    if AUTHOR_BAD_RE.is_match(first) {
        return String::new();
    }
    if first.chars().count() > 40 {
        return String::new();
    }
    taxonomy::clean_author(first)
}

/// 豆瓣池 -> 候选（评分/热度/新鲜度/上榜时长加权）。
pub fn build_douban_candidates(
    pool: &[DoubanItem],
    owned: &HashSet<String>,
    current_year: i32,
    excluded: &HashSet<String>,
) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    for item in pool {
        let title = taxonomy::clean_text(&item.title);
        let key = taxonomy::core_key(&title);
        if key.is_empty() || excluded.contains(&key) || is_owned(&title, owned) {
            continue;
        }
        let rating = item.rating;
        let votes = item.votes;
        if rating < DOUBAN_MIN_RATING || votes < DOUBAN_MIN_VOTES {
            continue;
        }
        let mut cat = taxonomy::primary_category(&format!(
            "{} {}",
            taxonomy::category_title(&title),
            item.abstract_
        ));
        if cat == "其他" {
            // 对齐 Python `_douban_category`：只看栏目/标签映射（不再次按标题兜底）。
            cat = taxonomy::category_from_tags(&item.tags, &item.sections);
        }
        let family = taxonomy::family_of(&cat);
        if family == "other" {
            continue;
        }
        let quality = clamp01((rating - 7.0) / 2.0);
        let heat = clamp01((votes.max(1) as f64).log10() / 4.5);
        let year = published_year(item);
        let recency = if year > 0 {
            clamp01((year - 2012) as f64 / (current_year - 2012).max(1) as f64)
        } else {
            0.0
        };
        let steady = clamp01(item.streak as f64 / 4.0) * 0.15;
        let score = 2.0
            + 1.6 * taxonomy::family_weight(&cat)
            + 1.2 * quality
            + 0.8 * heat
            + 0.6 * recency
            + steady;

        let mut note_bits: Vec<String> = Vec::new();
        let sections: Vec<&String> = item
            .sections
            .iter()
            .filter(|section| section.as_str() != "全部")
            .collect();
        if !sections.is_empty() {
            let joined = sections
                .iter()
                .take(2)
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("、");
            note_bits.push(format!("豆瓣{}", joined));
        }
        if rating != 0.0 {
            note_bits.push(format!("★{:.1}（{}人评价）", rating, votes));
        }
        if item.streak >= 2 {
            note_bits.push(format!("连续上榜 {} 个月", item.streak));
        }
        let note = if note_bits.is_empty() {
            format!("豆瓣热榜；对口方向：{}", cat)
        } else {
            note_bits.join("；")
        };

        out.push(Candidate {
            title: title.clone(),
            raw_title: title,
            author: douban_author(item),
            source: "douban".to_string(),
            source_label: source_label("douban").to_string(),
            category: cat,
            family,
            score: round3(score),
            key,
            rec_rank: 999,
            rating,
            votes,
            url: item.url.clone(),
            cover: item.cover.clone(),
            note,
            abstract_text: item.abstract_.clone(),
            raw_tags: item.tags.clone(),
            ..Default::default()
        });
    }
    out
}

// ------------------------------------------------------------------ 历史与打分

/// 从 booklists 表读近 N 天的已选书目：core_key -> [日期...]。
pub fn load_history(conn: &Connection, day: &str, days: i64) -> HashMap<String, Vec<String>> {
    let Ok(today) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return HashMap::new();
    };
    let today_ord = today.num_days_from_ce() as i64;
    let start_ord = today_ord - days;
    let Ok(mut stmt) = conn
        .prepare("SELECT day, payload FROM booklists WHERE day <= ?1 ORDER BY day DESC LIMIT ?2")
    else {
        return HashMap::new();
    };
    let Ok(rows) = stmt.query_map(params![day, days.saturating_mul(2)], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    }) else {
        return HashMap::new();
    };
    let mut history: HashMap<String, Vec<String>> = HashMap::new();
    for row in rows.flatten() {
        let (row_day, payload) = row;
        let Ok(parsed_day) = NaiveDate::parse_from_str(&row_day, "%Y-%m-%d") else {
            continue;
        };
        if (parsed_day.num_days_from_ce() as i64) < start_ord {
            continue;
        }
        let Ok(payload_value) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        let Some(payload_obj) = payload_value.as_object() else {
            continue;
        };
        let Some(books) = payload_obj.get("books").and_then(|v| v.as_array()) else {
            continue;
        };
        for book in books {
            let Some(book_obj) = book.as_object() else {
                continue;
            };
            let title = value_text(book_obj.get("title"));
            let key = taxonomy::core_key(&title);
            if !key.is_empty() {
                history.entry(key).or_default().push(row_day.clone());
            }
        }
    }
    history
}

/// 近 3 天重罚、14 天内轻罚，返回「相对原始分的扣减比例」（0~0.45）。
pub fn recency_penalty(key: &str, history: &HashMap<String, Vec<String>>, day: &str) -> f64 {
    let Ok(today) = NaiveDate::parse_from_str(day, "%Y-%m-%d") else {
        return 0.0;
    };
    let mut min_delta: Option<i64> = None;
    if let Some(dates) = history.get(key) {
        for raw in dates {
            let Ok(prev) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") else {
                continue;
            };
            let delta = today.signed_duration_since(prev).num_days();
            if delta > 0 && delta <= 21 {
                min_delta = Some(match min_delta {
                    Some(current) => current.min(delta),
                    None => delta,
                });
            }
        }
    }
    let Some(delta) = min_delta else {
        return 0.0;
    };
    if delta <= 1 {
        0.45
    } else if delta <= 3 {
        0.40
    } else if delta <= 7 {
        0.25
    } else if delta <= 14 {
        0.12
    } else {
        0.05
    }
}

/// 基础分 + 每日微抖动 - 历史惩罚，但**不低于原始分的 60%**。
pub fn adjusted_score(item: &Candidate, day: &str, history: &HashMap<String, Vec<String>>) -> f64 {
    let base = item.score;
    let jitter = if item.source == "zhot" {
        0.0
    } else {
        let mut rng = StdRng::seed_from_u64(hash_seed(&[day, &item.source, &item.key]));
        rng.gen_range(-0.05..0.05)
    };
    let penalty = recency_penalty(&item.key, history, day) * base;
    (base + jitter - penalty).max(base * RECENCY_FLOOR)
}

// ------------------------------------------------------------------ 配额（按偏好家族）

/// 每个偏好家族的有效权重 = 默认权重 × (0.5 + 1.5 × 书库该家族占比) × 用户反馈偏置。
///
/// 书库是用户自己挑过的书，占比就是最强的口味信号：书库全是男频时男频权重翻倍，
/// 书库里完全没有的家族只保留一半（不至于完全消失，探索位仍能从那里补）。
/// 书库为空时 `library_share` 返回空表，所有家族退回默认权重（与老行为一致）。
pub fn family_weights(bias: &HashMap<String, f64>) -> BTreeMap<String, f64> {
    library_family_weights(bias, &HashMap::new())
}

/// 同 [`family_weights`]，但按书库实际占比调权。
///
/// `library_share` 是家族 → 该家族在书库里的占比（0~1），通常由
/// [`library_family_share`] 生成；空表时等于默认权重。
pub fn library_family_weights(
    bias: &HashMap<String, f64>,
    library_share: &HashMap<String, f64>,
) -> BTreeMap<String, f64> {
    let mut weights: BTreeMap<String, f64> = BTreeMap::new();
    for &(family, base) in INTEREST_WEIGHTS {
        if base <= 0.0 {
            continue;
        }
        let raw = bias.get(family).copied().unwrap_or(1.0);
        let factor = if raw == 0.0 { 1.0 } else { raw };
        // 书库占比只在该家族真的出现在书库里时才生效：
        // 没出现过 → 不动（书库为空时保持老行为）；
        // 出现在书库里 → (0.5 + 1.5 × 占比)，满格 2 倍、完全没有只留一半。
        let share = library_share.get(family).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let multiplier = if share > 0.0 { 0.5 + 1.5 * share } else { 1.0 };
        weights.insert(family.to_string(), base * multiplier * factor);
    }
    weights
}

/// 书库里每个偏好家族的占比（`family -> count / total`）。
///
/// 分类认不出的书（「其他」）不算进任何家族，避免它们稀释真正有信号的家族。
pub fn library_family_share(library: &[BookSeed]) -> HashMap<String, f64> {
    let mut counts: HashMap<String, f64> = HashMap::new();
    let mut total = 0usize;
    for row in library {
        if row.title.trim().is_empty() {
            continue;
        }
        total += 1;
        let category = taxonomy::primary_category(&taxonomy::category_title(&row.title));
        let family = taxonomy::family_of(&category);
        if family == "other" {
            continue;
        }
        *counts.entry(family).or_insert(0.0) += 1.0;
    }
    if total == 0 {
        return HashMap::new();
    }
    let total = total as f64;
    counts
        .into_iter()
        .map(|(family, count)| (family, count / total))
        .collect()
}

fn allocate_by_weights(
    want: i64,
    weights: &BTreeMap<String, f64>,
    bias: &HashMap<String, f64>,
) -> BTreeMap<String, i64> {
    if want <= 0 || weights.is_empty() {
        return BTreeMap::new();
    }
    let total = {
        let sum: f64 = weights.values().sum();
        if sum == 0.0 {
            1.0
        } else {
            sum
        }
    };
    let raw: HashMap<String, f64> = weights
        .iter()
        .map(|(family, weight)| (family.clone(), want as f64 * *weight / total))
        .collect();
    let mut quota: BTreeMap<String, i64> = raw
        .iter()
        .map(|(family, value)| (family.clone(), value.floor() as i64))
        .collect();
    let mut remainder = want - quota.values().sum::<i64>();

    let eligible = |family: &str| -> bool {
        let value = bias.get(family).copied().unwrap_or(1.0);
        let value = if value == 0.0 { 1.0 } else { value };
        value >= REMAINDER_BIAS_MIN
    };

    let mut order: Vec<String> = raw.keys().cloned().collect();
    order.sort_by(|a, b| {
        let raw_a = raw.get(a).copied().unwrap_or(0.0);
        let raw_b = raw.get(b).copied().unwrap_or(0.0);
        let frac_a = raw_a - raw_a.floor();
        let frac_b = raw_b - raw_b.floor();
        let weight_a = weights.get(a).copied().unwrap_or(0.0);
        let weight_b = weights.get(b).copied().unwrap_or(0.0);
        frac_b
            .total_cmp(&frac_a)
            .then_with(|| weight_b.total_cmp(&weight_a))
            .then_with(|| family_rank(a).cmp(&family_rank(b)))
            .then_with(|| a.cmp(b))
    });
    let mut pool: Vec<String> = order
        .iter()
        .filter(|family| eligible(family))
        .cloned()
        .collect();
    if pool.is_empty() {
        pool = order;
    }
    for family in pool {
        if remainder <= 0 {
            break;
        }
        *quota.entry(family).or_insert(0) += 1;
        remainder -= 1;
    }
    // 余数还没分完（家族数少于 want 的极端情况）：按权重从高到低继续补。
    while remainder > 0 {
        let best = weights
            .iter()
            .max_by(|(fa, wa), (fb, wb)| {
                wa.total_cmp(wb)
                    .then_with(|| family_rank(fb).cmp(&family_rank(fa)))
                    .then_with(|| fb.cmp(fa))
            })
            .map(|(family, _)| family.clone());
        let Some(best) = best else {
            break;
        };
        *quota.entry(best).or_insert(0) += 1;
        remainder -= 1;
    }
    quota.into_iter().filter(|(_, count)| *count > 0).collect()
}

/// 按权重用最大余数法把 want 个坑分给各偏好家族，并预留探索位。
///
/// - 主分配：`want * (1 - explore)` 个坑按权重分配（整数先落地，余数按小数从大到小补；
///   被反馈压到 `REMAINDER_BIAS_MIN` 以下的家族不参与余数抢位）；
/// - 探索位：`want * explore` 个坑从「权重最低、反馈最少」的家族里分配，每家族至多一席；
/// - `explore = 0` 时与旧行为完全一致。
pub fn allocate_family_quota(
    want: i64,
    weights: Option<&BTreeMap<String, f64>>,
    bias: &HashMap<String, f64>,
    explore: f64,
    feedback_counts: &HashMap<String, i64>,
) -> BTreeMap<String, i64> {
    let fallback_weights;
    let weights: &BTreeMap<String, f64> = match weights {
        Some(w) if !w.is_empty() => w,
        _ => {
            fallback_weights = family_weights(bias);
            &fallback_weights
        }
    };
    let want = want.max(COUNT_MIN);
    if weights.is_empty() {
        return BTreeMap::new();
    }
    let explore = explore.clamp(0.0, 0.5);
    // 对齐 Python `int(round(want * explore))` 的银行家舍入（0.5 -> 0）。
    let explore_slots = ((want as f64) * explore).round_ties_even() as i64;
    let main_want = (want - explore_slots).max(0);

    let mut quota = allocate_by_weights(main_want, weights, bias);
    if explore_slots > 0 {
        // 探索位：权重最低的 family 优先；权重相同时优先给用户反馈少的。
        let mut order: Vec<String> = weights.keys().cloned().collect();
        order.sort_by(|a, b| {
            let count_a = feedback_counts.get(a).copied().unwrap_or(0);
            let count_b = feedback_counts.get(b).copied().unwrap_or(0);
            let weight_a = weights.get(a).copied().unwrap_or(0.0);
            let weight_b = weights.get(b).copied().unwrap_or(0.0);
            count_a
                .cmp(&count_b)
                .then_with(|| weight_a.total_cmp(&weight_b))
                .then_with(|| a.cmp(b))
        });
        for family in order.into_iter().take(explore_slots as usize) {
            *quota.entry(family).or_insert(0) += 1;
        }
        // 探索位多于家族数时（每个家族最多 1 个探索位），多余的坑回按权重分配，
        // 保证配额总和始终等于 want。
        let assigned: i64 = quota.values().sum();
        if assigned < want {
            let extra = allocate_by_weights(want - assigned, weights, bias);
            for (family, count) in extra {
                *quota.entry(family).or_insert(0) += count;
            }
        }
    }
    quota.into_iter().filter(|(_, count)| *count > 0).collect()
}

/// 豆瓣这类无个性化的大众榜单最多占 ceil(count*0.3) 个坑。
pub fn douban_quota(want: i64) -> i64 {
    ((want.max(1) as f64) * DOUBAN_SHARE).ceil().max(1.0) as i64
}

fn sort_candidates_by_score<'a>(
    items: &'a [Candidate],
    history: &HashMap<String, Vec<String>>,
    day: &str,
) -> Vec<&'a Candidate> {
    let mut keyed: Vec<(f64, &Candidate)> = items
        .iter()
        .map(|item| (adjusted_score(item, day, history), item))
        .collect();
    keyed.sort_by(|(score_a, a), (score_b, b)| {
        score_b
            .total_cmp(score_a)
            .then(a.rec_rank.cmp(&b.rec_rank))
            .then(a.title.cmp(&b.title))
    });
    keyed.into_iter().map(|(_, item)| item).collect()
}

fn take_candidate(
    item: &Candidate,
    chosen: &mut Vec<Candidate>,
    chosen_keys: &mut HashSet<String>,
    used_families: &mut HashMap<String, i64>,
) {
    chosen.push(item.clone());
    chosen_keys.insert(item.key.clone());
    *used_families
        .entry(cand_family(item).to_string())
        .or_insert(0) += 1;
}

fn try_take_douban(
    item: &Candidate,
    chosen: &mut Vec<Candidate>,
    chosen_keys: &mut HashSet<String>,
    used_families: &mut HashMap<String, i64>,
    douban_left: &mut i64,
) -> bool {
    if *douban_left <= 0 || chosen_keys.contains(&item.key) {
        return false;
    }
    if cand_family(item) == "webnovel" {
        return false;
    }
    take_candidate(item, chosen, chosen_keys, used_families);
    *douban_left -= 1;
    true
}

/// 同页多样性计数：同一细分类型 / 同一作者最多选几本（v3.8 AC9）。
#[derive(Default)]
struct DiversityCaps {
    subcategories: HashMap<String, i64>,
    authors: HashMap<String, i64>,
}

impl DiversityCaps {
    fn allows(&self, item: &Candidate) -> bool {
        if let Some(sub) = subcategory_key(item) {
            if self.subcategories.get(&sub).copied().unwrap_or(0) >= MAX_PER_SUBCATEGORY {
                return false;
            }
        }
        let author = taxonomy::author_key(&item.author);
        if !author.is_empty()
            && self.authors.get(&author).copied().unwrap_or(0) >= MAX_PER_AUTHOR
        {
            return false;
        }
        true
    }

    fn record(&mut self, item: &Candidate) {
        if let Some(sub) = subcategory_key(item) {
            *self.subcategories.entry(sub).or_insert(0) += 1;
        }
        let author = taxonomy::author_key(&item.author);
        if !author.is_empty() {
            *self.authors.entry(author).or_insert(0) += 1;
        }
    }
}

/// 细分类型键（分类优先，没有分类就从书名里的【类型】取）；取不到返回 `None`。
fn subcategory_key(item: &Candidate) -> Option<String> {
    let category = if item.category.trim().is_empty() {
        taxonomy::category_title(&item.title)
    } else {
        item.category.clone()
    };
    let primary = taxonomy::primary_category(&category);
    if primary.is_empty() || primary == "其他" {
        None
    } else {
        Some(primary)
    }
}

/// 按偏好家族配额选书：个性化来源优先，豆瓣只补缺口。
///
/// 1. 每个家族先按配额从个性化来源里取；
/// 2. 个性化供不上的家族，才用豆瓣补，且豆瓣总量不超过 `douban_quota(want)`；
/// 3. 豆瓣永远不补 webnovel；
/// 4. 仍有缺口时从个性化来源跨家族补满，最后才动用豆瓣余量。
#[allow(clippy::too_many_arguments)]
pub fn choose_books(
    personalized: &[Candidate],
    douban: &[Candidate],
    history: &HashMap<String, Vec<String>>,
    day: &str,
    want: i64,
    weights: Option<&BTreeMap<String, f64>>,
    bias: &HashMap<String, f64>,
    feedback_counts: &HashMap<String, i64>,
) -> Vec<Candidate> {
    let want = want.max(COUNT_MIN);
    let quota = allocate_family_quota(want, weights, bias, 0.0, feedback_counts);
    let personalized_sorted = sort_candidates_by_score(personalized, history, day);
    let douban_sorted = sort_candidates_by_score(douban, history, day);

    let mut by_family: HashMap<String, Vec<&Candidate>> = HashMap::new();
    for item in &personalized_sorted {
        by_family
            .entry(cand_family(item).to_string())
            .or_default()
            .push(*item);
    }
    let mut douban_by_family: HashMap<String, Vec<&Candidate>> = HashMap::new();
    for item in &douban_sorted {
        douban_by_family
            .entry(cand_family(item).to_string())
            .or_default()
            .push(*item);
    }

    // 家族顺序：配额大的先选（保证强项先拿满）。
    let weights_map = weights.filter(|w| !w.is_empty());
    let mut family_order: Vec<&String> = quota.keys().collect();
    family_order.sort_by(|a, b| {
        let quota_a = quota.get(a.as_str()).copied().unwrap_or(0);
        let quota_b = quota.get(b.as_str()).copied().unwrap_or(0);
        let weight_a = weights_map
            .map(|w| w.get(a.as_str()).copied().unwrap_or(0.0))
            .unwrap_or(0.0);
        let weight_b = weights_map
            .map(|w| w.get(b.as_str()).copied().unwrap_or(0.0))
            .unwrap_or(0.0);
        quota_b
            .cmp(&quota_a)
            .then_with(|| weight_b.total_cmp(&weight_a))
            .then_with(|| family_rank(a).cmp(&family_rank(b)))
            .then_with(|| a.cmp(b))
    });

    let mut chosen: Vec<Candidate> = Vec::new();
    let mut chosen_keys: HashSet<String> = HashSet::new();
    let mut used_families: HashMap<String, i64> = HashMap::new();
    let mut douban_left = douban_quota(want);
    // v3.8 AC9：同页多样性上限（同一细分类型最多 2 本、同一作者最多 1 本）。
    let mut caps = DiversityCaps::default();

    for family in family_order {
        let need = quota.get(family.as_str()).copied().unwrap_or(0);
        if let Some(items) = by_family.get(family.as_str()) {
            for item in items {
                if used_families.get(family.as_str()).copied().unwrap_or(0) >= need {
                    break;
                }
                if !chosen_keys.contains(&item.key) && caps.allows(item) {
                    take_candidate(item, &mut chosen, &mut chosen_keys, &mut used_families);
                    caps.record(item);
                }
            }
        }
        if used_families.get(family.as_str()).copied().unwrap_or(0) < need
            && family.as_str() != "webnovel"
        {
            if let Some(items) = douban_by_family.get(family.as_str()) {
                for item in items {
                    if used_families.get(family.as_str()).copied().unwrap_or(0) >= need
                        || douban_left <= 0
                    {
                        break;
                    }
                    if caps.allows(item)
                        && try_take_douban(
                            item,
                            &mut chosen,
                            &mut chosen_keys,
                            &mut used_families,
                            &mut douban_left,
                        )
                    {
                        caps.record(item);
                    }
                }
            }
        }
    }

    // 仍有缺口：个性化来源跨家族补满（仍受多样性上限约束）。
    if (chosen.len() as i64) < want {
        for item in &personalized_sorted {
            if (chosen.len() as i64) >= want {
                break;
            }
            if !chosen_keys.contains(&item.key) && caps.allows(item) {
                take_candidate(item, &mut chosen, &mut chosen_keys, &mut used_families);
                caps.record(item);
            }
        }
    }

    // 最后才动用豆瓣余量（仍受总量上限约束，且不碰 webnovel）。
    if (chosen.len() as i64) < want {
        for item in &douban_sorted {
            if (chosen.len() as i64) >= want || douban_left <= 0 {
                break;
            }
            if caps.allows(item)
                && try_take_douban(
                    item,
                    &mut chosen,
                    &mut chosen_keys,
                    &mut used_families,
                    &mut douban_left,
                )
            {
                caps.record(item);
            }
        }
    }

    // 候选不够（多样性上限卡住了）：放宽「同类型 / 同作者」上限重跑补缺，别让书单缺本。
    // 家族配额与豆瓣总量上限照旧遵守。
    if (chosen.len() as i64) < want {
        for item in &personalized_sorted {
            if (chosen.len() as i64) >= want {
                break;
            }
            if !chosen_keys.contains(&item.key) {
                take_candidate(item, &mut chosen, &mut chosen_keys, &mut used_families);
            }
        }
    }
    if (chosen.len() as i64) < want {
        for item in &douban_sorted {
            if (chosen.len() as i64) >= want || douban_left <= 0 {
                break;
            }
            try_take_douban(
                item,
                &mut chosen,
                &mut chosen_keys,
                &mut used_families,
                &mut douban_left,
            );
        }
    }

    chosen.truncate(want as usize);
    chosen
}

// ------------------------------------------------------------------ 输出字段

fn zlib_url_for(title: &str, base: Option<&str>) -> String {
    match base
        .map(|b| b.trim().trim_end_matches('/'))
        .filter(|b| !b.is_empty())
    {
        Some(base) => catalog::zlib_url_with(title, base),
        None => catalog::zlib_url_default(title),
    }
}

/// 正规购买 / 搜索入口（Z-Library 之外的参考链接）。
pub fn buy_links(title: &str, url: &str, base: Option<&str>) -> Vec<BuyLink> {
    // 与 Python `urllib.parse.quote(title)` 一致：斜杠保持原样（Z-Library 的 safe='' 会编码）。
    let query = urlencoding::encode(title).replace("%2F", "/");
    let zlib = zlib_url_for(title, base);
    let mut links: Vec<BuyLink> = Vec::with_capacity(5);
    links.push(BuyLink {
        name: "Z-Library".to_string(),
        url: zlib,
    });
    if url.is_empty() {
        links.push(BuyLink {
            name: "豆瓣搜".to_string(),
            url: format!(
                "https://search.douban.com/book/subject_search?search_text={}",
                query
            ),
        });
    } else {
        links.push(BuyLink {
            name: "豆瓣".to_string(),
            url: url.to_string(),
        });
    }
    links.push(BuyLink {
        name: "京东搜".to_string(),
        url: format!("https://search.jd.com/Search?keyword={}", query),
    });
    links.push(BuyLink {
        name: "当当搜".to_string(),
        url: format!("https://search.dangdang.com/?key={}", query),
    });
    links.push(BuyLink {
        name: "多抓鱼".to_string(),
        url: format!("https://www.duozhuayu.com/search/book/{}", query),
    });
    links
}

/// 作者 / 出版信息一行摘要。
pub fn meta_line(author: &str, abstract_text: &str) -> String {
    let cleaned = taxonomy::clean_author(author);
    if cleaned.is_empty() {
        taxonomy::clean_text(abstract_text)
    } else {
        cleaned
    }
}

fn fallback_why_text(source: &str, title: &str, category: &str, rating: f64, votes: u64) -> String {
    let category = if category.is_empty() {
        "其他"
    } else {
        category
    };
    if source == "douban" && rating != 0.0 {
        return format!(
            "豆瓣 {:.1} 分、{} 人评价，属于{}方向的口碑新书。",
            rating, votes, category
        );
    }
    if source == "zhot" {
        return format!(
            "Z-Library 中文热门搜索里靠前的{}，适合作为近期备选。",
            category
        );
    }
    format!(
        "按你的书库口味挑出的{}新书《{}》，和已收藏的方向最接近。",
        category, title
    )
}

/// 没启用大模型（或调用失败）时的模板推荐理由。
pub fn fallback_why_candidate(item: &Candidate) -> String {
    fallback_why_text(
        &item.source,
        &item.title,
        &item.category,
        item.rating,
        item.votes,
    )
}

/// 给每本书补模板 `why`；`why_source` 默认 `"template"`。
pub fn enrich_why_template(books: &mut [Book]) {
    for book in books.iter_mut() {
        if book.why_source.is_empty() {
            book.why_source = "template".to_string();
        }
        if book.why.is_empty() {
            book.why = fallback_why_text(
                &book.source,
                &book.title,
                &book.category,
                book.rating,
                book.votes,
            );
        }
    }
}

/// 内部候选 -> 契约里的 Book。
pub fn candidate_to_book(item: &Candidate, base: Option<&str>) -> Book {
    let title = item.title.clone();
    let zlib_url = zlib_url_for(&title, base);
    let category = if item.category.is_empty() {
        "其他".to_string()
    } else {
        item.category.clone()
    };
    let family = if item.family.is_empty() {
        "other".to_string()
    } else {
        item.family.clone()
    };
    Book {
        title: title.clone(),
        author: taxonomy::clean_author(&item.author),
        source: item.source.clone(),
        source_label: item.source_label.clone(),
        category,
        family,
        tags: item.tags.clone(),
        key: item.key.clone(),
        taste: item.taste,
        rating: round1(item.rating),
        rating_scale: if item.source == "douban" { 10.0 } else { 5.0 },
        composite: round2(item.composite),
        votes: item.votes,
        note: item.note.clone(),
        why: item.why.clone(),
        why_source: item.why_source.clone(),
        zlib_url: zlib_url.clone(),
        buy_links: buy_links(&title, &item.url, base),
        meta: meta_line(&item.author, &item.abstract_text),
        ratings: item.ratings.clone(),
        cover: item.cover.clone(),
    }
}

fn html_unescape(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let Some(end_rel) = after.find(';') else {
            out.push_str(after);
            return out;
        };
        if end_rel > 12 {
            out.push('&');
            rest = &after[1..];
            continue;
        }
        let entity = &after[1..end_rel];
        let replacement: Option<String> = match entity {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".to_string()),
            "gt" => Some(">".to_string()),
            "quot" => Some("\"".to_string()),
            "apos" => Some("'".to_string()),
            "nbsp" => Some("\u{00a0}".to_string()),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string())
            }
            _ if entity.starts_with('#') => entity[1..]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string()),
            _ => None,
        };
        match replacement {
            Some(text) => {
                out.push_str(&text);
                rest = &after[end_rel + 1..];
            }
            None => {
                out.push('&');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 解析大模型返回的「序号. 理由」逐行文本，按序号映射回 `core_key(书名)`，理由截断 120 字符。
pub fn parse_llm_reasons(reply: &str, books: &[Book]) -> HashMap<String, String> {
    let mut reasons: HashMap<String, String> = HashMap::new();
    for line in reply.lines() {
        let unescaped = html_unescape(line);
        let Some(caps) = LLM_LINE_RE.captures(&unescaped) else {
            continue;
        };
        let Ok(index) = caps[1].parse::<usize>() else {
            continue;
        };
        let text = caps[2]
            .trim()
            .trim_matches(|c| "「」\"'“”".contains(c))
            .to_string();
        if index >= 1 && index <= books.len() && !text.is_empty() {
            let truncated: String = text.chars().take(120).collect();
            reasons.insert(taxonomy::core_key(&books[index - 1].title), truncated);
        }
    }
    reasons
}

// ------------------------------------------------------------------ 口味打分

/// 给候选打多维标签，并按口味模型重新算分（每个候选独立确定性随机源）。
///
/// 最终分 = 原分 × (0.5 + 0.8 × taste) × (1 + 0.3 × composite / 10)。
pub fn annotate(
    items: &mut [Candidate],
    taste: &taste::TasteMap,
    prior: &HashMap<String, f64>,
    seed: &str,
) {
    for item in items.iter_mut() {
        let tag_list = tags::tag_book(&item.title, &item.author, &item.category);
        item.tags = tag_list.clone();
        let mut rng = StdRng::seed_from_u64(hash_seed(&[seed, &item.key]));
        let sampled = taste::score_tags(&tag_list, taste, prior, &mut rng);
        item.taste = round3(sampled);
        let base = item.score;
        item.base_score = round3(base);
        let composite = item.composite;
        item.score = round3(
            base * (0.5 + TASTE_WEIGHT * sampled) * (1.0 + COMPOSITE_BONUS * composite / 10.0),
        );
    }
}

fn candidate_ratings(item: &Candidate, douban_pool: &[DoubanItem]) -> Vec<RatingItem> {
    let mut out: Vec<RatingItem> = Vec::new();
    let rating = item.rating;
    let source = item.source.as_str();
    if rating > 0.0 {
        if source == "douban" {
            out.push(RatingItem {
                source: "douban".to_string(),
                score: round2(rating.min(10.0)),
                ..Default::default()
            });
        } else {
            // Z-Library 系列（zrec / zhot / zsearch）是 5 分制，归一到 0~10。
            out.push(RatingItem {
                source: "zlib".to_string(),
                score: round2((rating / 5.0 * 10.0).min(10.0)),
                ..Default::default()
            });
        }
    }
    if source != "douban" && !item.key.is_empty() {
        for d in douban_pool {
            if taxonomy::core_key(&d.title) == item.key {
                let dr = d.rating;
                if dr > 0.0 {
                    out.push(RatingItem {
                        source: "douban".to_string(),
                        score: round2(dr.min(10.0)),
                        ..Default::default()
                    });
                }
                break;
            }
        }
    }
    out
}

// ------------------------------------------------------------------ 主流程

/// 构建选项。`count == 0` 视为未显式指定（按默认 10 本）；`explore_ratio` 会被夹在 0~0.5。
pub struct BuildOptions {
    /// 想要本数；0 视为未显式指定（默认 10），有效范围 1~50。
    pub count: usize,
    /// 是否允许调用 `searcher`（`generate` 热路径会强制关闭）。
    pub allow_network: bool,
    /// 探索位比例（默认 0.2；`build_with_pool` 内夹在 0~0.5）。
    pub explore_ratio: f64,
    /// "YYYY-MM-DD"；空则使用本地当天。
    pub today: String,
    /// 豆瓣新鲜度分母使用的年份；0 则使用本地当年。
    pub current_year: i32,
    /// Z-Library 入口（不带尾部斜杠）；空则用默认入口。
    pub zlib_base: String,
    /// 调用方传入的豆瓣候选池；为空时内部 `load_douban_pool()` 读本地缓存。
    pub douban_pool: Vec<DoubanItem>,
    /// 定向搜索回调；只在 `allow_network = true` 且缓存未命中时调用。
    pub searcher: Option<Box<dyn Fn(&str) -> Vec<Value>>>,
    /// 是否按成人词表过滤候选（默认 `true`；对应设置 `zlib_hide_adult`）。
    pub hide_adult: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            count: 0,
            allow_network: false,
            explore_ratio: 0.2,
            today: String::new(),
            current_year: 0,
            zlib_base: String::new(),
            douban_pool: Vec::new(),
            searcher: None,
            hide_adult: true,
        }
    }
}

impl Clone for BuildOptions {
    /// `Box<dyn Fn>` 本身不可克隆：克隆出的选项保留所有配置字段，但 `searcher` 置空。
    /// 需要继续做定向搜索时，请显式重新构造 options 并传入 `searcher`。
    fn clone(&self) -> Self {
        Self {
            count: self.count,
            allow_network: self.allow_network,
            explore_ratio: self.explore_ratio,
            today: self.today.clone(),
            current_year: self.current_year,
            zlib_base: self.zlib_base.clone(),
            douban_pool: self.douban_pool.clone(),
            searcher: None,
            hide_adult: self.hide_adult,
        }
    }
}

impl std::fmt::Debug for BuildOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuildOptions")
            .field("count", &self.count)
            .field("allow_network", &self.allow_network)
            .field("explore_ratio", &self.explore_ratio)
            .field("today", &self.today)
            .field("current_year", &self.current_year)
            .field("zlib_base", &self.zlib_base)
            .field("douban_pool", &self.douban_pool)
            .field("searcher", &self.searcher.as_ref().map(|_| "<fn>"))
            .field("hide_adult", &self.hide_adult)
            .finish()
    }
}

/// 返回 (今日书单, 候选池)。候选池 = 按最终分降序、排除已选书后的前 `want * 3` 本。
pub fn build_with_pool(
    conn: &Connection,
    opts: &BuildOptions,
) -> rusqlite::Result<(Vec<Book>, Vec<Book>)> {
    let want = target_count(opts.count);
    let day = resolve_day(&opts.today);
    let snap = catalog::snapshot(conn)?;
    let library = catalog::library_rows(conn)?;
    let downloads = catalog::snapshot_downloads(conn)?;

    let owned = owned_keys(&library, &downloads);
    let excluded = feedback::disliked_keys(conn)?;
    let bias = feedback::family_bias(conn)?;
    // 书库 + 下载记录都是用户主动挑过的书，一起当口味来源。
    let mut library_all = library.clone();
    library_all.extend(downloads.iter().filter(|row| !row.title.trim().is_empty()).cloned());
    let weights = library_family_weights(&bias, &library_family_share(&library_all));

    let (zrec, zhot) = build_online_candidates(
        &library,
        &snap.zrecommend,
        &snap.zlib_hot_queries,
        &downloads,
        Some(&owned),
        &excluded,
        opts.hide_adult,
    );
    let mut personalized: Vec<Candidate> = Vec::with_capacity(zhot.len() + zrec.len());
    personalized.extend(zhot);
    personalized.extend(zrec);

    // 探索机制：给一部分坑位留作「非主力方向」。
    let explore = opts.explore_ratio.clamp(0.0, 0.5);
    let feedback_counts = feedback::family_counts(conn)?;
    let quota = allocate_family_quota(
        want as i64,
        Some(&weights),
        &bias,
        explore,
        &feedback_counts,
    );
    let mut supplied: HashMap<String, i64> = HashMap::new();
    for item in &personalized {
        *supplied.entry(cand_family(item).to_string()).or_insert(0) += 1;
    }
    let mut gaps: Vec<String> = quota
        .iter()
        .filter(|(family, need)| supplied.get(family.as_str()).copied().unwrap_or(0) < **need)
        .map(|(family, _)| family.clone())
        .collect();
    gaps.sort_by(|a, b| {
        let gap_a = quota.get(a.as_str()).copied().unwrap_or(0)
            - supplied.get(a.as_str()).copied().unwrap_or(0);
        let gap_b = quota.get(b.as_str()).copied().unwrap_or(0)
            - supplied.get(b.as_str()).copied().unwrap_or(0);
        gap_b
            .cmp(&gap_a)
            .then_with(|| family_rank(a).cmp(&family_rank(b)))
            .then_with(|| a.cmp(b))
    });
    // 定向搜索补充供给：按缺口派生的词 + 同步阶段预热过的热门搜索词
    // （v3.5 AC1 点5：书单候选要包含 `search_cache` 派生候选，否则「为你推荐」
    //  在公开推荐池很薄时会一直空着）。这里只读缓存，不联网。
    {
        let library_titles: Vec<String> = library.iter().map(|row| row.title.clone()).collect();
        let liked = feedback::liked_authors(conn)?;
        // v3.8 AC9：搜索词按多维口味派生，不再无条件塞写死的热门词。
        // v3.10 AC6：缺口家族的方向词放在最前 —— 之前 `wanted_families` 是死参数
        // （两处调用都传 `&[]`），缺口信息实际没进搜索词；现在真的用上。
        let mut keywords = gaps
            .iter()
            .flat_map(|family| search_genres(family).iter().cloned())
            .collect::<Vec<&'static str>>()
            .into_iter()
            .map(|s| s.to_string())
            .collect::<Vec<String>>();
        keywords.extend(taste_search_keywords(
            conn,
            &library_titles,
            &liked,
            SEARCH_MAX_QUERIES,
        ));
        let keywords: Vec<String> = keywords
            .into_iter()
            .filter(|word| !word.trim().is_empty())
            .take(SEARCH_MAX_QUERIES)
            .collect();
        let mut known_keys: HashSet<String> =
            personalized.iter().map(|item| item.key.clone()).collect();
        let extra = build_search_candidates(
            conn,
            &keywords,
            &owned,
            &excluded,
            &mut known_keys,
            &day,
            opts.allow_network,
            opts.searcher.as_deref(),
            opts.hide_adult,
        );
        if !extra.is_empty() {
            personalized.extend(extra);
        }
    }

    let douban_pool = if opts.douban_pool.is_empty() {
        load_douban_pool()
    } else {
        opts.douban_pool.clone()
    };
    let current_year = if opts.current_year != 0 {
        opts.current_year
    } else {
        current_year_now()
    };
    let mut douban = build_douban_candidates(&douban_pool, &owned, current_year, &excluded);

    // 综合分：在打分前先按本地数据算出，作为排序加分项。
    for item in personalized.iter_mut() {
        item.composite = taste::composite_score(&candidate_ratings(item, &douban_pool));
    }
    for item in douban.iter_mut() {
        item.composite = taste::composite_score(&candidate_ratings(item, &douban_pool));
    }

    // v3.8 AC9：多维口味图传播。书库 / 下载记录当种子，候选当待打分，
    // 图传播分（0~1）按 GRAPH_WEIGHT 乘进当前分 —— 同作者 / 同标签簇的候选被「传染」加分。
    apply_graph_scores(&library, &downloads, &mut personalized, &mut douban);

    // v3.10 AC5：用户自评分（4–5 星加权、0–2 星降权）。未评分的书不在表里，不加权也不降权。
    let user_ratings = store_user_ratings(conn);
    apply_user_ratings(&user_ratings, &mut personalized, &mut douban);

    // 口味建模：标签 + Thompson 采样打分。书库与下载记录一起算先验。
    let taste_map = taste::load_taste(conn)?;
    let prior = taste::library_prior(&library_all);
    annotate(&mut personalized, &taste_map, &prior, &format!("{day}|p"));
    annotate(&mut douban, &taste_map, &prior, &format!("{day}|d"));

    let history_data = load_history(conn, &day, HISTORY_KEEP_DAYS);
    let chosen = choose_books(
        &personalized,
        &douban,
        &history_data,
        &day,
        want as i64,
        Some(&weights),
        &bias,
        &feedback_counts,
    );

    // 候选池：书单里的书排除在外。按和书单同一套口味权重分家族取（每家族 3 倍配额），
    // 取不满的再按总分补齐——否则豆瓣高分书会把池子占满，「换一批」换出来的还是豆瓣榜。
    let chosen_keys: HashSet<String> = chosen.iter().map(|item| item.key.clone()).collect();
    let pool_cap = want * POOL_FACTOR;
    let mut pool_source: Vec<&Candidate> = personalized
        .iter()
        .chain(douban.iter())
        .filter(|item| !chosen_keys.contains(&item.key))
        .collect();
    pool_source.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut pool: Vec<&Candidate> = Vec::with_capacity(pool_cap);
    let mut used_keys: HashSet<String> = HashSet::new();
    let pool_quota = allocate_family_quota(
        pool_cap as i64,
        Some(&weights),
        &bias,
        explore,
        &feedback_counts,
    );
    let mut families: Vec<&String> = pool_quota.keys().collect();
    families.sort_by(|a, b| family_rank(a).cmp(&family_rank(b)).then_with(|| a.cmp(b)));
    for family in families {
        let limit = pool_quota.get(family).copied().unwrap_or(0);
        if limit <= 0 {
            continue;
        }
        let mut taken = 0i64;
        for item in &pool_source {
            if pool.len() >= pool_cap || taken >= limit {
                break;
            }
            if cand_family(item) == family.as_str() && used_keys.insert(item.key.clone()) {
                pool.push(*item);
                taken += 1;
            }
        }
    }
    for item in &pool_source {
        if pool.len() >= pool_cap {
            break;
        }
        if used_keys.insert(item.key.clone()) {
            pool.push(*item);
        }
    }

    let base_storage = {
        let trimmed = opts.zlib_base.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    };
    let base = base_storage.as_deref();
    let books: Vec<Book> = chosen
        .iter()
        .map(|item| candidate_to_book(item, base))
        .collect();
    let pool_books: Vec<Book> = pool
        .iter()
        .map(|item| candidate_to_book(item, base))
        .collect();
    Ok((books, pool_books))
}

fn generate_inner(
    conn: &Connection,
    opts: &BuildOptions,
    count_override: Option<usize>,
) -> rusqlite::Result<Booklist> {
    let want = match count_override {
        Some(count) => count.clamp(COUNT_MIN as usize, COUNT_MAX as usize),
        None => target_count(opts.count),
    };
    let day = resolve_day(&opts.today);
    let build_opts = BuildOptions {
        count: want,
        allow_network: false,
        explore_ratio: opts.explore_ratio,
        today: day.clone(),
        current_year: opts.current_year,
        zlib_base: opts.zlib_base.clone(),
        douban_pool: opts.douban_pool.clone(),
        searcher: None,
        hide_adult: opts.hide_adult,
    };
    let (mut books, pool) = build_with_pool(conn, &build_opts)?;
    enrich_why_template(&mut books);

    // 多源评分：只用本地已有数据（豆瓣池 / Z-Library / 豆瓣缓存），不发外网请求。
    let douban_pool = if opts.douban_pool.is_empty() {
        load_douban_pool()
    } else {
        opts.douban_pool.clone()
    };
    ratings::attach_many(conn, &mut books, &douban_pool, false, None);
    for book in books.iter_mut() {
        book.composite = taste::composite_score(&book.ratings);
    }

    save_booklist(conn, &day, &books, &pool)?;
    Ok(Booklist {
        ok: None,
        day,
        count: books.len() as i64,
        books,
        pool,
        refilled: None,
    })
}

/// 生成并保存当天的书单（不调用大模型，不发起网络请求）。
pub fn generate(conn: &Connection, opts: &BuildOptions) -> rusqlite::Result<Booklist> {
    generate_inner(conn, opts, None)
}

/// 把当天书单（和候选池）写进 booklists 表；同一天重跑就覆盖。
pub fn save_booklist(
    conn: &Connection,
    day: &str,
    books: &[Book],
    pool: &[Book],
) -> rusqlite::Result<()> {
    let payload = serde_json::to_string(&json!({
        "day": day,
        "count": books.len(),
        "books": books,
        "pool": pool,
    }))
    .unwrap_or_else(|_| "{}".to_string());
    conn.execute(
        "INSERT INTO booklists(day, count, payload, created_at) VALUES(?1, ?2, ?3, ?4) \
         ON CONFLICT(day) DO UPDATE SET count = excluded.count, payload = excluded.payload, \
         created_at = excluded.created_at",
        params![day, books.len() as i64, payload, now_secs()],
    )?;
    Ok(())
}

fn parse_books_value(value: Option<&Value>) -> Vec<Book> {
    value
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| serde_json::from_value::<Book>(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// 读某天的书单；没有就返回 None。
pub fn get_booklist(conn: &Connection, day: &str) -> rusqlite::Result<Option<Booklist>> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT day, payload FROM booklists WHERE day = ?1",
            params![day],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((row_day, payload)) = row else {
        return Ok(None);
    };
    let Ok(data) = serde_json::from_str::<Value>(&payload) else {
        return Ok(None);
    };
    let Some(obj) = data.as_object() else {
        return Ok(None);
    };
    let Some(books_val) = obj.get("books").filter(|v| v.is_array()) else {
        return Ok(None);
    };
    let books = parse_books_value(Some(books_val));
    let pool = parse_books_value(obj.get("pool"));
    Ok(Some(Booklist {
        ok: None,
        day: row_day,
        count: books.len() as i64,
        books,
        pool,
        refilled: None,
    }))
}

/// 取当天书单；缓存本数少于目标时从候选池纯本地补足（不重算、不发网络）。
pub fn today_booklist(
    conn: &Connection,
    count: Option<usize>,
    opts: &BuildOptions,
) -> rusqlite::Result<Booklist> {
    let want = match count {
        Some(value) => value.clamp(COUNT_MIN as usize, COUNT_MAX as usize),
        None => target_count(opts.count),
    };
    let day = resolve_day(&opts.today);
    let cached = get_booklist(conn, &day)?;
    let Some(mut cached) = cached.filter(|item| !item.books.is_empty()) else {
        return generate_inner(conn, opts, Some(want));
    };
    if cached.books.len() >= want {
        return Ok(cached);
    }

    // 缓存本数少于目标：从候选池按顺序补足，纯本地、不重算。
    let pool = cached.pool.clone();
    let mut used: HashSet<String> = cached.books.iter().map(|book| book.key.clone()).collect();
    let mut added: Vec<Book> = Vec::new();
    for candidate in &pool {
        if cached.books.len() + added.len() >= want {
            break;
        }
        if candidate.key.is_empty() || used.contains(&candidate.key) {
            continue;
        }
        used.insert(candidate.key.clone());
        added.push(candidate.clone());
    }
    if !added.is_empty() {
        enrich_why_template(&mut added);
        cached.books.extend(added);
    }
    cached.count = cached.books.len() as i64;
    save_booklist(conn, &day, &cached.books, &pool)?;
    Ok(cached)
}

/// 换一批：从候选池里换一组没出现过的书；已点「喜欢」的书保留。
pub fn reshuffle(
    conn: &Connection,
    count: Option<usize>,
    opts: &BuildOptions,
) -> rusqlite::Result<Booklist> {
    let day = resolve_day(&opts.today);
    let data = get_booklist(conn, &day)?;
    let Some(data) = data else {
        return generate_inner(conn, opts, count);
    };
    if data.pool.is_empty() {
        return generate_inner(conn, opts, count);
    }

    let want = match count {
        Some(value) if value > 0 => value.clamp(COUNT_MIN as usize, COUNT_MAX as usize),
        _ => {
            let fallback = if opts.count > 0 {
                opts.count
            } else if data.count > 0 {
                data.count as usize
            } else {
                10
            };
            fallback.clamp(COUNT_MIN as usize, COUNT_MAX as usize)
        }
    };

    let pool = data.pool.clone();
    let liked: HashSet<String> = feedback::list_feedback(conn)?
        .into_iter()
        .filter(|row| row.verdict == "like")
        .map(|row| row.title_key)
        .collect();
    let kept: Vec<Book> = data
        .books
        .iter()
        .filter(|book| !book.key.is_empty() && liked.contains(&book.key))
        .cloned()
        .collect();
    let kept_keys: HashSet<String> = kept.iter().map(|book| book.key.clone()).collect();
    let mut candidates: Vec<Book> = pool
        .iter()
        .filter(|book| !kept_keys.contains(&book.key))
        .cloned()
        .collect();
    {
        use rand::seq::SliceRandom;
        candidates.shuffle(&mut rand::thread_rng());
    }

    let mut picked: Vec<Book> = kept;
    picked.extend(candidates);
    picked.truncate(want);
    if picked.is_empty() {
        return Ok(Booklist {
            ok: None,
            day,
            count: 0,
            books: Vec::new(),
            pool: Vec::new(),
            refilled: None,
        });
    }
    enrich_why_template(&mut picked);
    save_booklist(conn, &day, &picked, &pool)?;
    Ok(Booklist {
        ok: None,
        day,
        count: picked.len() as i64,
        books: picked,
        pool: Vec::new(),
        refilled: None,
    })
}

/// 把书单里被点「不感兴趣」的书清掉，可选从候选池补回来。
pub fn refill(
    conn: &Connection,
    day: Option<&str>,
    only_remove: bool,
    opts: &BuildOptions,
) -> rusqlite::Result<Booklist> {
    let day_resolved = match day.map(|d| d.trim()).filter(|d| !d.is_empty()) {
        Some(explicit) => explicit.to_string(),
        None => resolve_day(&opts.today),
    };
    let data = get_booklist(conn, &day_resolved)?;
    let Some(data) = data else {
        return generate_inner(conn, opts, None);
    };

    let pool = data.pool.clone();
    let disliked = feedback::disliked_keys(conn)?;
    let mut books: Vec<Book> = data
        .books
        .into_iter()
        .filter(|book| !disliked.contains(&book.key))
        .collect();
    let raw_want = if data.count > 0 {
        data.count
    } else if !books.is_empty() {
        books.len() as i64
    } else {
        10
    };
    let want = raw_want.clamp(COUNT_MIN, COUNT_MAX) as usize;

    if only_remove || books.len() >= want || pool.is_empty() {
        save_booklist(conn, &day_resolved, &books, &pool)?;
        return Ok(Booklist {
            ok: None,
            day: day_resolved,
            count: books.len() as i64,
            books,
            pool: Vec::new(),
            refilled: None,
        });
    }

    let mut used: HashSet<String> = books.iter().map(|book| book.key.clone()).collect();
    let mut added: Vec<Book> = Vec::new();
    for candidate in &pool {
        if books.len() + added.len() >= want {
            break;
        }
        if candidate.key.is_empty()
            || used.contains(&candidate.key)
            || disliked.contains(&candidate.key)
        {
            continue;
        }
        used.insert(candidate.key.clone());
        added.push(candidate.clone());
    }
    let refilled_count = added.len() as i64;
    if !added.is_empty() {
        enrich_why_template(&mut added);
        books.extend(added);
    }
    save_booklist(conn, &day_resolved, &books, &pool)?;
    Ok(Booklist {
        ok: None,
        day: day_resolved,
        count: books.len() as i64,
        books,
        pool: Vec::new(),
        refilled: Some(refilled_count),
    })
}

/// 最近 N 天的书单（新的在前，最多 120 天）。
pub fn history(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<Booklist>> {
    let raw_limit = if limit == 0 { 14 } else { limit };
    let limit = raw_limit.clamp(1, 120);
    let mut stmt = conn.prepare("SELECT day, payload FROM booklists ORDER BY day DESC LIMIT ?1")?;
    let rows = stmt.query_map(params![limit], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out: Vec<Booklist> = Vec::new();
    for row in rows {
        let (row_day, payload) = row?;
        let Ok(data) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        let Some(obj) = data.as_object() else {
            continue;
        };
        let books = parse_books_value(obj.get("books"));
        out.push(Booklist {
            ok: None,
            day: row_day,
            count: books.len() as i64,
            books,
            pool: Vec::new(),
            refilled: None,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Snapshot;
    use crate::schema;
    use serde_json::json;

    fn empty_bias() -> HashMap<String, f64> {
        HashMap::new()
    }

    fn empty_counts() -> HashMap<String, i64> {
        HashMap::new()
    }

    fn empty_set() -> HashSet<String> {
        HashSet::new()
    }

    fn candidate(key: &str, family: &str, score: f64, source: &str) -> Candidate {
        Candidate {
            title: key.to_string(),
            key: key.to_string(),
            family: family.to_string(),
            score,
            source: source.to_string(),
            rec_rank: 999,
            ..Default::default()
        }
    }

    fn approx(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} != {b}");
    }

    // ------------------------------------------------------------------ 已拥有

    #[test]
    fn owned_keys_and_is_owned() {
        let library = vec![BookSeed {
            title: "斗破苍穹（典藏版）".into(),
            author: "天蚕土豆".into(),
        }];
        let downloads = vec![BookSeed {
            title: "毛泽东选集（1-7卷）".into(),
            author: "".into(),
        }];
        let owned = owned_keys(&library, &downloads);
        assert!(owned.contains("斗破苍穹"));
        assert!(owned.contains("毛泽东选集"));
        assert!(is_owned("斗破苍穹", &owned));
        assert!(is_owned("斗破苍穹：典藏版", &owned));
        assert!(is_owned("", &owned));
        assert!(!is_owned("三体", &owned));

        // 整词口径（v3.10 AC6-M4）：书库有「围城」不再误杀「围城之外」，
        // 书库有「活着的人」也不再误杀「活着」。
        let mut short = HashSet::new();
        short.insert("围城".to_string());
        assert!(!is_owned("围城之外", &short));

        let mut long = HashSet::new();
        long.insert("斗罗大陆系列".to_string());
        assert!(!is_owned("斗罗大陆系列之龙王传说", &long), "整词不相等就不算已拥有");
        // 归一化后确实同键的书仍然合并（版本 / 卷号差异由 core_key 处理）。
        let mut same = HashSet::new();
        same.insert(taxonomy::core_key("斗破苍穹：典藏版").to_string());
        assert!(is_owned("斗破苍穹", &same), "同书不同版本仍应合并");
    }

    #[test]
    fn is_owned_whole_word_does_not_kill_substring_titles() {
        // v3.10 AC6-M4 的真实反例：书库有「活着的人」时，「活着」不该被误杀。
        let mut owned = HashSet::new();
        owned.insert(taxonomy::core_key("活着的人").to_string());
        assert!(!is_owned("活着", &owned), "书库有「活着的人」不能误杀「活着」");
        // 书库确实有「活着」时仍然排除。
        owned.insert(taxonomy::core_key("活着").to_string());
        assert!(is_owned("活着", &owned));
        assert!(is_owned("活着（余华）", &owned), "括号版本归一化后仍算已拥有");
    }

    #[test]
    fn rejected_checks_excluded_keys() {
        let item = candidate("k1", "webnovel", 3.0, "zrec");
        assert!(!_rejected(&item, &empty_set()));
        let mut excluded = HashSet::new();
        excluded.insert("k1".to_string());
        assert!(_rejected(&item, &excluded));
        let mut other = HashSet::new();
        other.insert("k2".to_string());
        assert!(!_rejected(&item, &other));
    }

    // ------------------------------------------------------------------ 权重与配额

    #[test]
    fn family_weights_scale_with_bias() {
        // 书库为空（不传书库占比）：默认权重 × 反馈偏置
        let base = family_weights(&empty_bias());
        approx(base["webnovel"], 0.46);
        approx(base["literature"], 0.11);

        let bias = HashMap::from([
            ("webnovel".to_string(), 1.5),
            ("literature".to_string(), 0.5),
        ]);
        let biased = family_weights(&bias);
        approx(biased["webnovel"], base["webnovel"] * 1.5);
        approx(biased["literature"], base["literature"] * 0.5);
        approx(biased["history"], base["history"]);

        // 书库占比不参与（空表）时，与老行为逐家族完全一致
        assert_eq!(
            library_family_weights(&bias, &HashMap::new()),
            family_weights(&bias)
        );
    }

    #[test]
    fn empty_library_falls_back_to_default_weights() {
        // 书库为空：与写死默认值完全一致（老行为不回归）
        let empty = library_family_share(&[]);
        assert!(empty.is_empty());
        assert_eq!(
            library_family_weights(&empty_bias(), &empty),
            family_weights(&empty_bias())
        );
        // 没有任何书库信息时，所有家族退回默认权重
        let blanks = vec![BookSeed::default(), BookSeed::default()];
        assert_eq!(
            library_family_weights(&empty_bias(), &library_family_share(&blanks)),
            family_weights(&empty_bias())
        );
    }

    #[test]
    fn library_share_scales_family_weights() {
        // 书库 20 本全男频 + 20 本诗歌：男频权重翻倍，文学（诗歌）同样抬到 2 倍。
        let library: Vec<BookSeed> = (0..20)
            .map(|i| BookSeed {
                title: format!("神墓{i}"),
                author: "辰东".into(),
            })
            .chain((0..20).map(|i| BookSeed {
                title: format!("飞鸟集{i}"),
                author: "泰戈尔".into(),
            }))
            .collect();
        let share = library_family_share(&library);
        assert!((share["webnovel"] - 0.5).abs() < 1e-12, "share={share:?}");
        assert!((share["literature"] - 0.5).abs() < 1e-12, "share={share:?}");

        let weights = library_family_weights(&empty_bias(), &share);
        approx(weights["webnovel"], 0.46 * (0.5 + 1.5 * 0.5));
        approx(weights["literature"], 0.11 * (0.5 + 1.5 * 0.5));
        // 书库里没出现的家族权重不动（保持默认，不因为书库小就被压掉）
        approx(weights["scifi"], 0.04);
        assert!(
            weights.values().sum::<f64>() > 0.0,
            "权重表不能为空"
        );
    }

    #[test]
    fn library_family_share_ignores_unknown_categories() {
        // 「其他」不算进任何家族，不稀释有信号的家族
        let library = vec![
            BookSeed {
                title: "神墓".into(),
                author: String::new(),
            },
            BookSeed {
                title: "某个完全不认识的标题".into(),
                author: String::new(),
            },
        ];
        let share = library_family_share(&library);
        assert_eq!(share.len(), 1);
        assert!((share["webnovel"] - 0.5).abs() < 1e-12, "share={share:?}");
    }

    #[test]
    fn quota_scales_with_count() {
        for want in [3_i64, 5, 10, 20] {
            let quota = allocate_family_quota(want, None, &empty_bias(), 0.0, &empty_counts());
            assert_eq!(
                quota.values().sum::<i64>(),
                want,
                "count={want} 配额总和不对：{quota:?}"
            );
        }
    }

    #[test]
    fn webnovel_gets_the_most_slots() {
        let quota = allocate_family_quota(10, None, &empty_bias(), 0.0, &empty_counts());
        assert_eq!(quota.get("webnovel").copied(), Some(4));
        assert_eq!(quota.get("webnovel"), quota.values().max());
        assert!(quota.get("literature").copied().unwrap_or(0) <= 1);
        assert_eq!(quota.get("suspense").copied(), Some(1));
        assert_eq!(quota.get("scifi").copied(), None);
    }

    #[test]
    fn small_count_gives_top_families_one_each() {
        let quota = allocate_family_quota(3, None, &empty_bias(), 0.0, &empty_counts());
        assert_eq!(quota.values().sum::<i64>(), 3);
        assert_eq!(quota.get("webnovel").copied(), Some(1));
        assert_eq!(quota.get("suspense").copied(), Some(1));
        assert_eq!(quota.get("psychology").copied(), Some(1));
    }

    #[test]
    fn quota_ignores_heavily_disliked_family() {
        let bias = HashMap::from([("literature".to_string(), 0.5)]);
        let quota = allocate_family_quota(10, None, &bias, 0.0, &empty_counts());
        assert!(quota.get("literature").copied().unwrap_or(0) <= 1);
        assert_eq!(quota.values().sum::<i64>(), 10);
    }

    #[test]
    fn explore_zero_matches_legacy_behaviour() {
        let legacy = allocate_by_weights(10, &family_weights(&empty_bias()), &empty_bias());
        let zero = allocate_family_quota(10, None, &empty_bias(), 0.0, &empty_counts());
        assert_eq!(zero, legacy);
    }

    #[test]
    fn explore_keeps_total_quota() {
        for explore in [0.0_f64, 0.1, 0.2, 0.35, 0.5] {
            let quota = allocate_family_quota(10, None, &empty_bias(), explore, &empty_counts());
            assert_eq!(
                quota.values().sum::<i64>(),
                10,
                "explore={explore}: {quota:?}"
            );
        }
    }

    #[test]
    fn explore_adds_low_weight_family_without_breaking_budget() {
        let plain = allocate_family_quota(10, None, &empty_bias(), 0.0, &empty_counts());
        let explored = allocate_family_quota(10, None, &empty_bias(), 0.2, &empty_counts());
        assert!(!plain.contains_key("scifi"));
        assert!(explored.get("scifi").copied().unwrap_or(0) >= 1);
        let extra: HashSet<&String> = explored
            .keys()
            .filter(|k| !plain.contains_key(*k))
            .collect();
        assert!(!extra.is_empty() && extra.len() <= 2);
        for family in extra {
            assert!(!matches!(
                family.as_str(),
                "webnovel" | "suspense" | "psychology"
            ));
        }
        let gained: i64 = explored
            .iter()
            .map(|(family, count)| (count - plain.get(family).copied().unwrap_or(0)).max(0))
            .sum();
        assert!(gained <= 2);
        assert_eq!(explored.values().sum::<i64>(), 10);
    }

    #[test]
    fn explore_slots_pick_low_weight_families_at_20() {
        let quota = allocate_family_quota(20, None, &empty_bias(), 0.2, &empty_counts());
        assert_eq!(quota.values().sum::<i64>(), 20);
        assert!(quota
            .keys()
            .any(|f| matches!(f.as_str(), "scifi" | "learning" | "business")));
    }

    #[test]
    fn explore_ratio_is_clamped() {
        let at_half = allocate_family_quota(10, None, &empty_bias(), 0.5, &empty_counts());
        let at_nine = allocate_family_quota(10, None, &empty_bias(), 0.9, &empty_counts());
        assert_eq!(at_half, at_nine);
        let at_zero = allocate_family_quota(10, None, &empty_bias(), 0.0, &empty_counts());
        let at_negative = allocate_family_quota(10, None, &empty_bias(), -0.9, &empty_counts());
        assert_eq!(at_zero, at_negative);
        assert_eq!(at_half.values().sum::<i64>(), 10);
    }

    #[test]
    fn single_slot_always_returns_webnovel() {
        // 1 * 0.5 在 Python round() 下是 0（银行家舍入），主分配 1 个坑给 webnovel。
        for explore in [0.0_f64, 0.2, 0.5] {
            let quota = allocate_family_quota(1, None, &empty_bias(), explore, &empty_counts());
            assert_eq!(quota.values().sum::<i64>(), 1);
            assert_eq!(quota.len(), 1);
            assert_eq!(quota.keys().next().map(|s| s.as_str()), Some("webnovel"));
        }
    }

    #[test]
    fn explore_prefers_families_with_less_feedback() {
        let counts = HashMap::from([
            ("scifi".to_string(), 10_i64),
            ("business".to_string(), 2_i64),
        ]);
        let quota = allocate_family_quota(10, None, &empty_bias(), 0.5, &counts);
        assert_eq!(quota.values().sum::<i64>(), 10);
        assert_eq!(quota.get("scifi").copied().unwrap_or(0), 0);
        assert!(quota.get("learning").copied().unwrap_or(0) >= 1);

        let plain = allocate_family_quota(10, None, &empty_bias(), 0.5, &empty_counts());
        assert!(plain.get("scifi").copied().unwrap_or(0) >= 1);
    }

    #[test]
    fn explore_overflow_falls_back_to_weight_allocation() {
        for (want, explore) in [(20_i64, 0.5_f64), (50, 0.5), (50, 0.2)] {
            let quota = allocate_family_quota(want, None, &empty_bias(), explore, &empty_counts());
            assert_eq!(
                quota.values().sum::<i64>(),
                want,
                "want={want}, explore={explore}: {quota:?}"
            );
        }
    }

    #[test]
    fn douban_quota_capped() {
        assert_eq!(douban_quota(10), 3);
        assert_eq!(douban_quota(20), 6);
        assert_eq!(douban_quota(3), 1);
        assert_eq!(douban_quota(1), 1);
        assert_eq!(douban_quota(0), 1);
    }

    // ------------------------------------------------------------------ 选书

    #[test]
    fn douban_never_fills_webnovel() {
        let personalized = vec![candidate("k1", "webnovel", 5.0, "zrec")];
        let douban = vec![candidate("k2", "webnovel", 9.0, "douban")];
        let chosen = choose_books(
            &personalized,
            &douban,
            &HashMap::new(),
            "2026-01-01",
            1,
            None,
            &empty_bias(),
            &empty_counts(),
        );
        assert_eq!(
            chosen
                .iter()
                .map(|item| item.key.as_str())
                .collect::<Vec<_>>(),
            vec!["k1"]
        );
    }

    #[test]
    fn douban_fills_gaps_but_respects_cap() {
        let weights = BTreeMap::from([
            ("webnovel".to_string(), 0.5),
            ("literature".to_string(), 0.5),
        ]);
        let personalized: Vec<Candidate> = (0..10)
            .map(|i| candidate(&format!("w{i}"), "webnovel", 5.0 - i as f64 * 0.01, "zrec"))
            .collect();
        let douban: Vec<Candidate> = (0..10)
            .map(|i| {
                candidate(
                    &format!("d{i}"),
                    "literature",
                    6.0 - i as f64 * 0.01,
                    "douban",
                )
            })
            .collect();
        let chosen = choose_books(
            &personalized,
            &douban,
            &HashMap::new(),
            "2026-01-01",
            10,
            Some(&weights),
            &empty_bias(),
            &empty_counts(),
        );
        assert_eq!(chosen.len(), 10);
        let web = chosen.iter().filter(|c| c.family == "webnovel").count();
        let lit = chosen.iter().filter(|c| c.family == "literature").count();
        assert_eq!(web, 7);
        assert_eq!(lit, 3);
        assert_eq!(douban_quota(10), 3);
        let unique: HashSet<&str> = chosen.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(unique.len(), chosen.len());
    }

    #[test]
    fn douban_remainder_only_after_personalized_exhausted() {
        let weights = BTreeMap::from([
            ("webnovel".to_string(), 0.8),
            ("literature".to_string(), 0.2),
        ]);
        let personalized = vec![candidate("w0", "webnovel", 5.0, "zrec")];
        let douban: Vec<Candidate> = (0..5)
            .map(|i| {
                candidate(
                    &format!("d{i}"),
                    "literature",
                    6.0 - i as f64 * 0.01,
                    "douban",
                )
            })
            .collect();
        let chosen = choose_books(
            &personalized,
            &douban,
            &HashMap::new(),
            "2026-01-01",
            4,
            Some(&weights),
            &empty_bias(),
            &empty_counts(),
        );
        assert_eq!(chosen.len(), 3);
        assert_eq!(chosen.iter().filter(|c| c.source == "douban").count(), 2);
        assert_eq!(chosen.iter().filter(|c| c.family == "webnovel").count(), 1);
    }

    // ------------------------------------------------------------------ 历史与轮换

    #[test]
    fn recency_penalty_ratios() {
        assert_eq!(recency_penalty("k", &HashMap::new(), "2026-01-20"), 0.0);
        let cases = [
            ("2026-01-19", 0.45),
            ("2026-01-17", 0.40),
            ("2026-01-13", 0.25),
            ("2026-01-06", 0.12),
            ("2026-01-05", 0.05),
            ("2025-12-30", 0.05),
            ("2025-12-29", 0.0),
            ("2026-01-20", 0.0),
        ];
        for (date, expected) in cases {
            let history = HashMap::from([("k".to_string(), vec![date.to_string()])]);
            approx(recency_penalty("k", &history, "2026-01-20"), expected);
        }
        // 多条历史取最近的一次。
        let history = HashMap::from([(
            "k".to_string(),
            vec!["2026-01-05".to_string(), "2026-01-15".to_string()],
        )]);
        approx(recency_penalty("k", &history, "2026-01-20"), 0.25);
    }

    #[test]
    fn adjusted_score_has_floor_and_zhot_no_jitter() {
        let zhot = candidate("abc", "webnovel", 3.0, "zhot");
        let history = HashMap::from([("abc".to_string(), vec!["2026-01-19".to_string()])]);
        approx(adjusted_score(&zhot, "2026-01-20", &HashMap::new()), 3.0);
        approx(adjusted_score(&zhot, "2026-01-20", &history), 1.8);

        let zrec = candidate("abc", "webnovel", 3.0, "zrec");
        approx(adjusted_score(&zrec, "2026-01-20", &history), 1.8);
        let with_penalty = adjusted_score(&zrec, "2026-01-20", &HashMap::new());
        assert!(with_penalty >= 2.95 && with_penalty <= 3.05);
        let first = adjusted_score(&zrec, "2026-01-20", &HashMap::new());
        let second = adjusted_score(&zrec, "2026-01-20", &HashMap::new());
        assert_eq!(first, second);
    }

    // ------------------------------------------------------------------ 口味打分

    #[test]
    fn annotate_empty_tags_uses_neutral_taste() {
        let mut items = vec![Candidate {
            key: "k".into(),
            score: 2.0,
            composite: 0.0,
            ..Default::default()
        }];
        annotate(&mut items, &BTreeMap::new(), &HashMap::new(), "seed");
        let item = &items[0];
        assert!(item.tags.is_empty());
        approx(item.taste, 0.5);
        approx(item.base_score, 2.0);
        approx(item.score, 1.8);
    }

    #[test]
    fn annotate_applies_taste_and_composite_formula() {
        let make = || {
            vec![Candidate {
                title: "三体".into(),
                author: "刘慈欣".into(),
                category: "科幻".into(),
                family: "scifi".into(),
                key: "三体".into(),
                score: 4.0,
                composite: 8.5,
                ..Default::default()
            }]
        };
        let mut first = make();
        annotate(
            &mut first,
            &BTreeMap::new(),
            &HashMap::new(),
            "2026-01-20|p",
        );
        let item = &first[0];
        assert!(!item.tags.is_empty());
        assert!(item.tags.iter().any(|hit| hit.dim == "genre"));
        assert!((0.0..=1.0).contains(&item.taste));
        approx(item.base_score, 4.0);
        let expected =
            4.0 * (0.5 + TASTE_WEIGHT * item.taste) * (1.0 + COMPOSITE_BONUS * 8.5 / 10.0);
        assert!(
            (item.score - round3(expected)).abs() < 0.02,
            "{} vs {}",
            item.score,
            expected
        );

        let mut second = make();
        annotate(
            &mut second,
            &BTreeMap::new(),
            &HashMap::new(),
            "2026-01-20|p",
        );
        assert_eq!(first, second);
    }

    // ------------------------------------------------------------------ 输出字段

    #[test]
    fn fallback_why_templates() {
        let douban = Candidate {
            source: "douban".into(),
            rating: 8.8,
            votes: 5000,
            category: "历史社科".into(),
            ..Default::default()
        };
        assert_eq!(
            fallback_why_candidate(&douban),
            "豆瓣 8.8 分、5000 人评价，属于历史社科方向的口碑新书。"
        );
        let zhot = Candidate {
            source: "zhot".into(),
            category: "男频网文".into(),
            ..Default::default()
        };
        assert_eq!(
            fallback_why_candidate(&zhot),
            "Z-Library 中文热门搜索里靠前的男频网文，适合作为近期备选。"
        );
        let zrec = Candidate {
            source: "zrec".into(),
            title: "三体".into(),
            category: "科幻".into(),
            ..Default::default()
        };
        assert_eq!(
            fallback_why_candidate(&zrec),
            "按你的书库口味挑出的科幻新书《三体》，和已收藏的方向最接近。"
        );
    }

    #[test]
    fn buy_links_has_five_entries() {
        let links = buy_links(
            "三体",
            "https://book.douban.com/subject/1/",
            Some("https://z.test/"),
        );
        assert_eq!(links.len(), 5);
        let q = urlencoding::encode("三体");
        assert_eq!(links[0].name, "Z-Library");
        assert_eq!(links[0].url, format!("https://z.test/s/{q}?"));
        assert_eq!(links[1].name, "豆瓣");
        assert_eq!(links[1].url, "https://book.douban.com/subject/1/");
        assert_eq!(links[2].name, "京东搜");
        assert_eq!(
            links[2].url,
            format!("https://search.jd.com/Search?keyword={q}")
        );
        assert_eq!(links[3].name, "当当搜");
        assert_eq!(
            links[3].url,
            format!("https://search.dangdang.com/?key={q}")
        );
        assert_eq!(links[4].name, "多抓鱼");
        assert_eq!(
            links[4].url,
            format!("https://www.duozhuayu.com/search/book/{q}")
        );

        let no_url = buy_links("三体", "", None);
        assert_eq!(no_url[1].name, "豆瓣搜");
        assert!(no_url[1].url.contains(&format!("search_text={q}")));
        assert!(no_url[0].url.starts_with("https://z-lib.by/s/"));

        // Python `quote()` 默认保留斜杠，Z-Library 链接（safe=''）则编码斜杠。
        let slash = buy_links("1/2", "", None);
        assert!(slash[0].url.ends_with("/s/1%2F2?"));
        assert!(slash[2].url.contains("keyword=1/2"));
    }

    #[test]
    fn meta_line_prefers_author_then_abstract() {
        assert_eq!(meta_line(" [美] 刘慈欣 ; 某人 ", "摘要"), "刘慈欣");
        assert_eq!(
            meta_line("", "  刘慈欣 / 重庆出版社  "),
            "刘慈欣 / 重庆出版社"
        );
        assert_eq!(meta_line("", ""), "");
    }

    #[test]
    fn candidate_to_book_matches_contract() {
        let mut item = candidate("三体", "scifi", 4.35, "zrec");
        item.title = "三体".into();
        item.author = "[美] 刘慈欣; 某人".into();
        item.source_label = "Z-推荐".into();
        item.category = "科幻".into();
        item.rating = 4.94;
        item.votes = 12;
        item.composite = 8.567;
        item.url = "https://book.douban.com/subject/1/".into();
        item.abstract_text = "刘慈欣 / 重庆出版社 / 2008 / 23.00元".into();
        item.taste = 0.61234;
        item.note = "备注".into();
        let book = candidate_to_book(&item, Some("https://z.test/"));
        assert_eq!(book.title, "三体");
        assert_eq!(book.author, "刘慈欣");
        assert_eq!(book.source, "zrec");
        assert_eq!(book.source_label, "Z-推荐");
        assert_eq!(book.category, "科幻");
        assert_eq!(book.family, "scifi");
        assert_eq!(book.key, "三体");
        assert_eq!(book.rating, 4.9);
        assert_eq!(book.rating_scale, 5.0);
        assert_eq!(book.composite, 8.57);
        assert_eq!(book.votes, 12);
        assert_eq!(book.taste, 0.61234);
        assert_eq!(book.meta, "刘慈欣");
        assert_eq!(
            book.zlib_url,
            format!("https://z.test/s/{}?", urlencoding::encode("三体"))
        );
        assert_eq!(book.buy_links.len(), 5);

        let douban = Candidate {
            title: "万历十五年".into(),
            source: "douban".into(),
            rating: 8.8,
            ..Default::default()
        };
        let book = candidate_to_book(&douban, None);
        assert_eq!(book.rating_scale, 10.0);
        assert_eq!(book.rating, 8.8);
        assert!(book.zlib_url.starts_with("https://z-lib.by/s/"));
    }

    #[test]
    fn enrich_why_template_fills_missing() {
        let zrec = Candidate {
            title: "三体".into(),
            category: "科幻".into(),
            source: "zrec".into(),
            ..Default::default()
        };
        let douban = Candidate {
            title: "万历十五年".into(),
            category: "历史社科".into(),
            source: "douban".into(),
            rating: 8.8,
            votes: 5000,
            ..Default::default()
        };
        let mut books = vec![
            candidate_to_book(&zrec, None),
            candidate_to_book(&douban, None),
            Book {
                title: "已有理由".into(),
                why: "模型写的".into(),
                why_source: "llm".into(),
                ..Default::default()
            },
        ];
        enrich_why_template(&mut books);
        assert_eq!(books[0].why_source, "template");
        assert_eq!(books[0].why, fallback_why_candidate(&zrec));
        assert_eq!(books[1].why, fallback_why_candidate(&douban));
        assert_eq!(books[2].why, "模型写的");
        assert_eq!(books[2].why_source, "llm");
    }

    #[test]
    fn parse_llm_reasons_maps_by_index() {
        let books = vec![
            Book {
                title: "三体".into(),
                ..Default::default()
            },
            Book {
                title: "活着（余华作品）".into(),
                ..Default::default()
            },
        ];
        let reply = "1. 《三体》值得一读\n2、「这是第二本的理由」\n3. 越界\nabc\n";
        let reasons = parse_llm_reasons(reply, &books);
        assert_eq!(
            reasons.get("三体").map(|s| s.as_str()),
            Some("《三体》值得一读")
        );
        assert_eq!(
            reasons.get("活着").map(|s| s.as_str()),
            Some("这是第二本的理由")
        );
        assert_eq!(reasons.len(), 2);

        let entities = parse_llm_reasons("1. Tom &amp; Jerry", &books);
        assert_eq!(
            entities.get("三体").map(|s| s.as_str()),
            Some("Tom & Jerry")
        );

        let long_reason = "长".repeat(200);
        let truncated = parse_llm_reasons(&format!("1. {long_reason}"), &books);
        assert_eq!(truncated.get("三体").map(|s| s.chars().count()), Some(120));

        assert!(parse_llm_reasons("", &books).is_empty());
    }

    // ------------------------------------------------------------------ 线上候选

    #[test]
    fn build_online_candidates_zrec_filters_and_scores() {
        let library = vec![BookSeed {
            title: "盗墓笔记".into(),
            author: "南派三叔".into(),
        }];
        let zrecommend = vec![
            json!({"title": "三体", "author": "刘慈欣"}),
            json!({"title": "三体", "author": "别人"}),
            json!({"title": "", "author": "x"}),
            json!({"title": "某本（略）", "author": "x"}),
            json!({"title": "盗墓笔记", "author": "南派三叔"}),
            json!({"title": "大奉打更人全12册", "author": "卖报小郎君"}),
            json!({"title": "随便一本书", "author": "x"}),
            json!({"title": "剑来", "author": ""}),
            json!({"title": "白夜行", "author": "东野圭吾"}),
        ];
        let mut excluded = HashSet::new();
        excluded.insert("白夜行".to_string());
        let hot: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        let (zrec, zhot) =
            build_online_candidates(&library, &zrecommend, &hot, &[], None, &excluded, true);
        assert!(zhot.is_empty());
        assert_eq!(
            zrec.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
            vec!["三体", "剑来"]
        );

        let first = &zrec[0];
        assert_eq!(first.title, "三体");
        assert_eq!(first.raw_title, "三体");
        assert_eq!(first.author, "刘慈欣");
        assert_eq!(first.source, "zrec");
        assert_eq!(first.source_label, "Z-Library 推荐");
        assert_eq!(first.category, "科幻");
        assert_eq!(first.family, "scifi");
        assert_eq!(first.rec_rank, 0);
        approx(
            first.score,
            round3(3.0 + 2.1 * taxonomy::family_weight("科幻")),
        );
        assert_eq!(
            first.note,
            "Z-Recommend 按账号口味算出的新书；对口方向：科幻"
        );

        let second = &zrec[1];
        assert_eq!(second.title, "剑来");
        assert_eq!(second.author, "烽火戏诸侯");
        assert_eq!(second.category, "男频网文");
        assert_eq!(second.family, "webnovel");
        assert_eq!(second.rec_rank, 7);
    }

    #[test]
    fn build_online_candidates_zhot_filters_and_scores() {
        let zrecommend = vec![json!({"title": "无关", "author": "卖报小郎君"})];
        let xuanhuan = vec![
            json!({"title": "大奉打更人", "author": "卖报小郎君", "language": "chinese", "rating": 5.0}),
            json!({"title": "完美世界", "author": "辰东", "language": "zh", "rating": 4.9}),
            json!({"title": "沙海", "author": "南派三叔", "language": "中文", "rating": 5.0}),
            json!({"title": "无敌玄幻", "author": "甲", "language": "chinese", "rating": 5.0}),
            json!({"title": "大奉打更人（典藏版）", "author": "卖报小郎君", "language": "chinese", "rating": 5.0}),
            json!({"title": "论玄幻", "author": "余华", "language": "chinese", "rating": 5.0}),
            json!({"title": "玄幻书", "author": "", "language": "chinese", "rating": 4.5}),
            json!({"title": "英文玄幻", "author": "甲", "language": "english", "rating": 5.0}),
            json!({"title": "低分玄幻", "author": "甲", "language": "chinese", "rating": 4.4}),
            json!({"title": "玄幻（略）", "author": "甲", "language": "chinese", "rating": 5.0}),
            json!({"title": "玄幻后续", "author": "甲", "language": "chinese", "rating": 5.0}),
        ];
        let psychology = vec![
            json!({"title": "被讨厌的勇气", "author": "岸见一郎", "language": "chinese", "rating": 5.0}),
        ];
        let ignored =
            vec![json!({"title": "玄幻词", "author": "甲", "language": "chinese", "rating": 5.0})];
        let mut hot = BTreeMap::new();
        hot.insert("玄幻".to_string(), xuanhuan);
        hot.insert("心理学".to_string(), psychology);
        hot.insert("无关词".to_string(), ignored);

        let (zrec, zhot) = build_online_candidates(
            &[],
            &zrecommend,
            &hot,
            &[],
            Some(&HashSet::new()),
            &HashSet::new(),
            true,
        );
        assert!(zrec.is_empty());
        let titles: Vec<&str> = zhot.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["大奉打更人", "完美世界", "玄幻书", "被讨厌的勇气"]
        );

        assert_eq!(zhot[0].source, "zhot");
        assert_eq!(zhot[0].source_label, "Z-Library 热门");
        assert_eq!(zhot[0].category, "男频网文");
        assert_eq!(zhot[0].family, "webnovel");
        assert_eq!(zhot[0].rec_rank, 1);
        approx(zhot[0].score, 6.08);
        assert_eq!(
            zhot[0].note,
            "Z-Library 搜索「玄幻」按热度排第 1；对口方向：男频网文"
        );

        assert_eq!(zhot[1].rec_rank, 2);
        approx(zhot[1].score, 5.975);

        assert_eq!(zhot[2].rec_rank, 7);
        approx(zhot[2].score, 5.7);

        assert_eq!(zhot[3].source_label, "Z-Library 热门");
        assert_eq!(zhot[3].category, "心理学自助");
        assert_eq!(zhot[3].family, "psychology");
        assert_eq!(zhot[3].rec_rank, 1);
        approx(
            zhot[3].score,
            round3(3.3 + 2.1 * taxonomy::family_weight("心理学自助") + 0.45 + 0.15),
        );
    }

    #[test]
    fn build_online_candidates_skips_zrec_keys_in_zhot() {
        let zrecommend = vec![json!({"title": "宿命之环", "author": "爱潜水的乌贼"})];
        let mut hot = BTreeMap::new();
        hot.insert(
            "玄幻".to_string(),
            vec![json!({"title": "宿命之环", "author": "爱潜水的乌贼", "language": "chinese", "rating": 5.0})],
        );
        let (zrec, zhot) = build_online_candidates(
            &[],
            &zrecommend,
            &hot,
            &[],
            Some(&HashSet::new()),
            &HashSet::new(),
            true,
        );
        assert_eq!(zrec.len(), 1);
        assert_eq!(zrec[0].key, "宿命之环");
        assert!(zhot.is_empty());
    }

    #[test]
    fn build_online_candidates_keeps_higher_score_for_same_hot_book() {
        let mut hot = BTreeMap::new();
        hot.insert(
            "玄幻".to_string(),
            vec![
                json!({"title": "官场玄幻", "author": "甲", "language": "chinese", "rating": 5.0}),
            ],
        );
        hot.insert(
            "官场".to_string(),
            vec![
                json!({"title": "官场玄幻", "author": "甲", "language": "chinese", "rating": 4.8}),
            ],
        );
        let (_, zhot) = build_online_candidates(
            &[],
            &[],
            &hot,
            &[],
            Some(&HashSet::new()),
            &HashSet::new(),
            true,
        );
        assert_eq!(zhot.len(), 1);
        approx(zhot[0].score, 6.0);
        assert_eq!(zhot[0].rec_rank, 1);
        assert_eq!(
            zhot[0].note,
            "Z-Library 搜索「玄幻」按热度排第 1；对口方向：男频网文"
        );
    }

    #[test]
    fn build_online_candidates_zhot_rejects_long_titles() {
        let long_title = format!("玄幻{}", "远".repeat(40));
        let mut hot = BTreeMap::new();
        hot.insert(
            "玄幻".to_string(),
            vec![
                json!({"title": long_title, "author": "甲", "language": "chinese", "rating": 5.0}),
            ],
        );
        let (_, zhot) = build_online_candidates(
            &[],
            &[],
            &hot,
            &[],
            Some(&HashSet::new()),
            &HashSet::new(),
            true,
        );
        assert!(zhot.is_empty());
    }

    // ------------------------------------------------------------------ 搜索词

    #[test]
    fn library_seed_ids_prefers_family_weight_and_skips_missing_id() {
        // v3.5 AC1：书库书的 id 当 Z-Recommend 种子；家族权重高 / 评分高的在前，
        // 没有 book_id 的行跳过，最多 30 个。
        let rows = vec![
            LibrarySeedRow {
                title: "斗破苍穹".into(),
                author: "天蚕土豆".into(),
                book_id: "1001".into(),
                rating: 4.5,
            },
            LibrarySeedRow {
                title: "Python 教程".into(),
                author: "".into(),
                book_id: "1002".into(),
                rating: 4.9,
            },
            LibrarySeedRow {
                title: "没有 id 的书".into(),
                author: "".into(),
                book_id: "".into(),
                rating: 5.0,
            },
            LibrarySeedRow {
                title: "遮天".into(),
                author: "辰东".into(),
                book_id: "1003".into(),
                rating: 4.0,
            },
        ];
        let ids = library_seed_ids(&rows);
        assert_eq!(ids.len(), 3, "没有 id 的行不应进种子：{ids:?}");
        // 男频（斗破苍穹 / 遮天，家族权重 0.46）排在「学习考证」之后仍按权重降序。
        assert!(
            ids[0] == "1001" || ids[0] == "1003",
            "男频网文应排在最前：{ids:?}"
        );
        assert_eq!(ids.last().unwrap(), "1002", "{ids:?}");
    }

    #[test]
    fn library_seed_ids_caps_at_thirty_and_dedupes() {
        let rows: Vec<LibrarySeedRow> = (1..=40)
            .map(|i| LibrarySeedRow {
                title: format!("书{i}"),
                author: String::new(),
                book_id: format!("b{i}"),
                rating: 4.0,
            })
            .collect();
        let ids = library_seed_ids(&rows);
        assert_eq!(ids.len(), ZREC_SEED_MAX, "{ids:?}");
        assert_eq!(ids.len(), ids.into_iter().collect::<HashSet<_>>().len(), "种子必须去重");
    }

    #[test]
    fn preheat_search_cache_writes_only_missing_keywords() {
        let conn = memory_conn();
        search_cache_put(&conn, "已有", "2026-12-27", &[json!({"title": "旧"})]);
        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let calls_in = calls.clone();
        let fetched = preheat_search_cache(
            &conn,
            &["已有".to_string(), "全新词".to_string(), "  ".to_string()],
            "2026-12-27",
            &|kw| {
                calls_in.lock().unwrap().push(kw.to_string());
                vec![json!({"title": format!("结果{kw}")})]
            },
        );
        assert_eq!(fetched, 1, "已缓存与空词都不该联网");
        assert_eq!(*calls.lock().unwrap(), vec!["全新词".to_string()]);
        let cards = search_cache_cards(&conn, &["全新词", "没有的词"]);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["title"], "结果全新词");
    }

    #[test]
    fn search_cache_cards_dedupes_across_keywords() {
        let conn = memory_conn();
        search_cache_put(&conn, "词A", "2026-12-27", &[json!({"title": "同一本书"})]);
        search_cache_put(&conn, "词B", "2026-12-27", &[json!({"title": "同一本书（套装）"})]);
        let cards = search_cache_cards(&conn, &["词A", "词B"]);
        assert_eq!(cards.len(), 1, "同键（去版本/套装后缀）只留一条：{cards:?}");
    }

    #[test]
    fn search_keywords_interleaves_and_truncates() {
        let titles: Vec<String> = ["斗破苍穹", "诡秘之主", "盗墓笔记", "围城"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let words = search_keywords(&titles, &HashSet::new(), &[], 6);
        assert_eq!(
            words,
            vec!["无限流", "盗墓", "文学", "玄幻", "悬疑", "都市"]
        );
    }

    #[test]
    fn search_keywords_wanted_families_come_first() {
        let titles = vec!["斗破苍穹".to_string()];
        let wanted = vec!["scifi".to_string()];
        let words = search_keywords(&titles, &HashSet::new(), &wanted, 6);
        assert_eq!(
            words,
            vec!["科幻", "无限流", "玄幻", "都市", "重生", "系统流"]
        );
    }

    #[test]
    fn search_keywords_appends_sorted_liked_authors() {
        let liked: HashSet<String> = ["余华", "东野圭吾"].iter().map(|s| s.to_string()).collect();
        let words = search_keywords(&[], &liked, &["scifi".to_string()], 6);
        assert_eq!(words, vec!["科幻", "东野圭吾", "余华"]);
    }

    #[test]
    fn search_keywords_limit_is_at_least_one() {
        let words = search_keywords(&[], &HashSet::new(), &["scifi".to_string()], 0);
        assert_eq!(words, vec!["科幻"]);
    }

    #[test]
    fn search_keywords_family_without_genres_falls_back_to_library_families() {
        let titles = vec!["斗破苍穹".to_string()];
        let wanted = vec!["learning".to_string()];
        let words = search_keywords(&titles, &HashSet::new(), &wanted, 6);
        assert_eq!(
            words,
            vec!["无限流", "玄幻", "都市", "重生", "系统流", "高武"]
        );
    }

    // ------------------------------------------------------------------ 搜索缓存

    fn memory_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn
    }

    #[test]
    fn search_cache_roundtrip_and_ttl() {
        let conn = memory_conn();
        let cards = vec![
            json!({"title": "道诡异仙", "author": "狐尾的笔", "rating": 5.0, "language": "chinese"}),
        ];
        search_cache_put(&conn, "玄幻", "2026-01-01", &cards);
        assert_eq!(search_cache_get(&conn, "玄幻").map(|c| c.len()), Some(1));

        let owned = HashSet::new();
        let excluded = HashSet::new();
        let mut known = HashSet::new();
        let out = build_search_candidates(
            &conn,
            &["玄幻".to_string()],
            &owned,
            &excluded,
            &mut known,
            "2026-02-01",
            false,
            None,
            true,
        );
        assert_eq!(out.len(), 1);
        let item = &out[0];
        assert_eq!(item.title, "道诡异仙");
        assert_eq!(item.source, "zsearch");
        assert_eq!(item.source_label, "Z-Library 搜索");
        assert_eq!(item.category, "男频网文");
        assert_eq!(item.family, "webnovel");
        assert_eq!(item.rec_rank, 1);
        approx(item.score, 5.75);
        assert_eq!(
            item.note,
            "Z-Library 搜索「玄幻」第 1 条；对口方向：男频网文"
        );
        assert!(known.contains("道诡异仙"));

        // TTL 过期后读不到缓存。
        let old = now_secs() - (SEARCH_CACHE_DAYS as f64 + 1.0) * 86400.0;
        conn.execute(
            "UPDATE search_cache SET created_at = ?1 WHERE keyword = '玄幻'",
            params![old],
        )
        .unwrap();
        assert!(search_cache_get(&conn, "玄幻").is_none());
        let mut known2 = HashSet::new();
        let out2 = build_search_candidates(
            &conn,
            &["玄幻".to_string()],
            &owned,
            &excluded,
            &mut known2,
            "2026-02-01",
            false,
            None,
            true,
        );
        assert!(out2.is_empty());
    }

    #[test]
    fn build_search_candidates_offline_never_calls_searcher() {
        let conn = memory_conn();
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let searcher = |keyword: &str| -> Vec<Value> {
            calls.borrow_mut().push(keyword.to_string());
            panic!("离线模式不该调用 searcher");
        };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let owned = HashSet::new();
        let excluded = HashSet::new();
        let mut known = HashSet::new();
        let out = build_search_candidates(
            &conn,
            &["没有缓存的词".to_string()],
            &owned,
            &excluded,
            &mut known,
            "2026-01-01",
            false,
            Some(searcher_ref),
            true,
        );
        assert!(out.is_empty());
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn build_search_candidates_network_writes_cache_then_reads_it_offline() {
        let conn = memory_conn();
        let calls = std::cell::RefCell::new(0usize);
        let searcher = |_: &str| -> Vec<Value> {
            *calls.borrow_mut() += 1;
            vec![
                json!({"title": "道诡异仙", "author": "狐尾的笔", "rating": 5.0, "language": "chinese"}),
            ]
        };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let owned = HashSet::new();
        let excluded = HashSet::new();
        let mut known = HashSet::new();
        let keywords = vec!["玄幻".to_string()];

        let out = build_search_candidates(
            &conn,
            &keywords,
            &owned,
            &excluded,
            &mut known,
            "2026-01-01",
            true,
            Some(searcher_ref),
            true,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(*calls.borrow(), 1);

        // 已写入缓存：再跑（即使允许联网）也不会调用 searcher。
        let mut known2 = HashSet::new();
        let out2 = build_search_candidates(
            &conn,
            &keywords,
            &owned,
            &excluded,
            &mut known2,
            "2026-01-02",
            true,
            Some(searcher_ref),
            true,
        );
        assert_eq!(out2.len(), 1);
        assert_eq!(*calls.borrow(), 1);
    }

    #[test]
    fn build_search_candidates_card_filters_and_rank_scoring() {
        let conn = memory_conn();
        let cards = vec![
            json!({"title": "道诡异仙", "author": "狐尾的笔", "rating": 5.0, "language": "chinese"}),
            json!({"title": "无名", "author": "", "rating": 5.0, "language": ""}),
            json!({"title": "大奉打更人全12册", "author": "卖报小郎君", "rating": 5.0, "language": "chinese"}),
            json!({"title": "完美世界", "author": "辰东", "rating": 4.4, "language": "chinese"}),
            json!({"title": "剑来", "author": "烽火戏诸侯", "rating": 4.9, "language": "zh"}),
            json!({"title": "剑来", "author": "烽火戏诸侯", "rating": 5.0, "language": "chinese"}),
            json!({"title": "盗墓笔记", "author": "南派三叔", "rating": 4.5, "language": "中文"}),
            json!({"title": "活着", "author": "余华", "rating": 4.8, "language": "chinese"}),
            json!({"title": "某本（略）", "author": "x", "rating": 5.0, "language": "chinese"}),
            json!({"title": "玄幻指南", "author": "x", "rating": 5.0, "language": "chinese"}),
            json!({"title": "无敌玄幻", "author": "x", "rating": 5.0, "language": "chinese"}),
            json!({"title": "玄幻故事", "author": "余华", "rating": 5.0, "language": "chinese"}),
            json!({"title": "三体", "author": "刘慈欣", "rating": 5.0, "language": "chinese"}),
            Value::String("not-an-object".to_string()),
            json!({"title": "沙丘", "author": "弗兰克", "rating": 5.0, "language": "chinese"}),
            json!({"title": "白夜行", "author": "东野圭吾", "rating": 5.0, "language": "chinese"}),
        ];
        let searcher = move |_: &str| -> Vec<Value> { cards.clone() };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let owned: HashSet<String> = ["三体"].iter().map(|s| s.to_string()).collect();
        let excluded: HashSet<String> = ["白夜行"].iter().map(|s| s.to_string()).collect();
        let mut known = HashSet::new();
        let mut out = build_search_candidates(
            &conn,
            &["玄幻".to_string()],
            &owned,
            &excluded,
            &mut known,
            "2026-01-01",
            true,
            Some(searcher_ref),
            true,
        );
        out.sort_by(|a, b| a.rec_rank.cmp(&b.rec_rank));
        let titles: Vec<&str> = out.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["道诡异仙", "剑来", "盗墓笔记", "沙丘"]);
        let ranks: Vec<i64> = out.iter().map(|c| c.rec_rank).collect();
        assert_eq!(ranks, vec![1, 5, 7, 15]);

        approx(out[0].score, 5.75);
        approx(out[1].score, 5.67);
        approx(out[2].score, 4.019);
        approx(out[3].score, 3.553);
        assert_eq!(out[1].source_label, "Z-Library 搜索");
        assert_eq!(
            out[2].note,
            "Z-Library 搜索「玄幻」第 7 条；对口方向：悬疑盗墓推理"
        );
        assert!(known.contains("道诡异仙"));
        assert!(known.contains("剑来"));
        assert!(known.contains("盗墓笔记"));
        assert!(known.contains("沙丘"));
        assert!(!known.contains("三体"));
        assert!(!known.contains("白夜行"));
    }

    #[test]
    fn build_search_candidates_uses_bracket_type_tag() {
        // v3.7：主标题分不出类型、但括号里写着类型的 Z-搜索标题，按类型标签归类，
        // 不再整批丢掉（否则「为你推荐」里 Z-搜索的书只剩个位数）。
        let conn = memory_conn();
        let searcher = |_: &str| -> Vec<Value> {
            vec![
                json!({"title": "万有引力[无限流]", "author": "骑鲸南去", "rating": 5.0, "language": "chinese"}),
                json!({"title": "左右班子(官场小说)（和人民的名义一样好看）", "author": "林可行", "rating": 5.0, "language": "chinese"}),
                json!({"title": "无名", "author": "", "rating": 5.0, "language": "chinese"}),
            ]
        };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let mut known = HashSet::new();
        let out = build_search_candidates(
            &conn,
            &["无限流".to_string()],
            &HashSet::new(),
            &HashSet::new(),
            &mut known,
            "2026-01-01",
            true,
            Some(searcher_ref),
            true,
        );
        let titles: Vec<&str> = out.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["万有引力[无限流]", "左右班子"]);
        assert_eq!(out[0].family, "webnovel");
        assert_eq!(out[1].category, "男频网文");
        assert!(!known.contains("无名"));
    }

    #[test]
    fn build_search_candidates_allows_empty_language() {
        let conn = memory_conn();
        let searcher = |_: &str| -> Vec<Value> {
            vec![json!({"title": "人类简史", "author": "尤瓦尔", "rating": 4.5})]
        };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let mut known = HashSet::new();
        let out = build_search_candidates(
            &conn,
            &["历史".to_string()],
            &HashSet::new(),
            &HashSet::new(),
            &mut known,
            "2026-01-01",
            true,
            Some(searcher_ref),
            true,
        );
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].category, "历史社科");
    }

    #[test]
    fn warm_search_cache_searches_once_and_then_reuses() {
        let conn = memory_conn();
        let calls = std::cell::RefCell::new(Vec::<String>::new());
        let searcher = |keyword: &str| -> Vec<Value> {
            calls.borrow_mut().push(keyword.to_string());
            vec![json!({"title": "道诡异仙", "rating": 5.0, "language": "chinese"})]
        };
        let searcher_ref: &dyn Fn(&str) -> Vec<Value> = &searcher;
        let keywords = vec!["玄幻".to_string(), "悬疑".to_string()];
        let first = warm_search_cache(&conn, &keywords, Some("2026-01-01"), 5, Some(searcher_ref));
        assert_eq!(
            first,
            WarmResult {
                searched: 2,
                cached: 0
            }
        );
        assert_eq!(*calls.borrow(), vec!["玄幻", "悬疑"]);
        let second = warm_search_cache(&conn, &keywords, Some("2026-01-01"), 5, Some(searcher_ref));
        assert_eq!(
            second,
            WarmResult {
                searched: 0,
                cached: 2
            }
        );
        assert_eq!(calls.borrow().len(), 2);
    }

    // ------------------------------------------------------------------ 豆瓣解析与候选

    #[test]
    fn parse_douban_chart_extracts_fields() {
        let html = r#"<div class="book-list"><ul>
<li class="media clearfix">
  <div class="media__body">
    <h2 class="clearfix">
      <a href="https://book.douban.com/subject/1/" class="">
        <span class="title">三体</span>
      </a>
    </h2>
    <p class="subject-abstract color-gray">刘慈欣 /
      重庆出版社 / 2008 / 23.00元</p>
    <div class="rating">
      <span class="font-small fleft">9.5</span>
      <span>(12345人评价)</span>
    </div>
    <div class="tags">
      <span class="tag">科幻</span>
      <span class="tag">连续上榜3个月</span>
      <span class="tag">小说</span>
      <span class="tag">科幻</span>
    </div>
  </div>
</li>
<li class="media clearfix"><div>没有标题的书</div></li>
</ul></div>"#;
        let items = parse_douban_chart(html, "全部");
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.title, "三体");
        assert_eq!(item.url, "https://book.douban.com/subject/1/");
        assert_eq!(item.abstract_, "刘慈欣 / 重庆出版社 / 2008 / 23.00元");
        assert_eq!(item.rating, 9.5);
        assert_eq!(item.votes, 12345);
        assert_eq!(item.tags, vec!["科幻", "小说"]);
        assert_eq!(item.streak, 3);
        assert_eq!(item.sections, vec!["全部"]);
        assert_eq!(item.source, "douban");
    }

    #[test]
    fn parse_douban_tag_extracts_fields() {
        let html = r#"<div class="item-list">
<li class="subject-item">
  <div class="info">
    <h2>
      <a href="https://book.douban.com/subject/2/" title="活着">
        活着<span> : 余华作品</span>
      </a>
    </h2>
    <div class="pub">余华 / 作家出版社 / 2012-8-1 / 20.00元</div>
    <div class="star"><span class="rating_nums">9.4</span><span>(9999人评价)</span></div>
  </div>
</li>
<li class="subject-item"><div class="info"><h2><a href="/x">无评分</a></h2></div></li>
</div>"#;
        let items = parse_douban_tag(html, "文学");
        assert_eq!(items.len(), 2);
        let item = &items[0];
        assert_eq!(item.title, "活着");
        assert_eq!(item.url, "https://book.douban.com/subject/2/");
        assert_eq!(item.abstract_, "余华 / 作家出版社 / 2012-8-1 / 20.00元");
        assert_eq!(item.rating, 9.4);
        assert_eq!(item.votes, 9999);
        assert_eq!(item.tags, vec!["文学"]);
        assert_eq!(item.sections, vec!["标签·文学"]);
        assert_eq!(item.streak, 0);
        assert_eq!(item.source, "douban");

        let second = &items[1];
        assert_eq!(second.title, "无评分");
        assert_eq!(second.rating, 0.0);
        assert_eq!(second.votes, 0);
        assert_eq!(second.abstract_, "");
    }

    #[test]
    fn merge_douban_pool_merges_duplicates() {
        let pool = vec![
            DoubanItem {
                title: "三体".into(),
                url: "u1".into(),
                abstract_: "短".into(),
                rating: 9.0,
                votes: 100,
                tags: vec!["科幻".into()],
                sections: vec!["全部".into()],
                streak: 1,
                source: "douban".into(),
                ..Default::default()
            },
            DoubanItem {
                title: "三体（精装版）".into(),
                url: "u2".into(),
                abstract_: "更长的出版信息".into(),
                rating: 9.5,
                votes: 500,
                tags: vec!["小说".into(), "科幻".into()],
                sections: vec!["小说".into()],
                streak: 3,
                source: "douban".into(),
                ..Default::default()
            },
            DoubanItem::default(),
        ];
        let merged = merge_douban_pool(pool);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "三体");
        assert_eq!(merged[0].url, "u1");
        assert_eq!(merged[0].abstract_, "更长的出版信息");
        assert_eq!(merged[0].rating, 9.5);
        assert_eq!(merged[0].votes, 500);
        assert_eq!(merged[0].streak, 3);
        assert_eq!(merged[0].tags, vec!["科幻", "小说"]);
        assert_eq!(merged[0].sections, vec!["全部", "小说"]);
    }

    #[test]
    fn published_year_takes_max_year_in_range() {
        let item = DoubanItem {
            abstract_: "刘慈欣 / 重庆出版社 / 2008 / 23.00元".into(),
            ..Default::default()
        };
        assert_eq!(published_year(&item), 2008);
        let item = DoubanItem {
            abstract_: "1970 / 2020重印 / 2012".into(),
            ..Default::default()
        };
        assert_eq!(published_year(&item), 2020);
        let item = DoubanItem {
            abstract_: "1949 / 2050".into(),
            ..Default::default()
        };
        assert_eq!(published_year(&item), 0);
        assert_eq!(published_year(&DoubanItem::default()), 0);
    }

    #[test]
    fn douban_author_extracts_first_segment() {
        let item = DoubanItem {
            abstract_: "刘慈欣 / 重庆出版社 / 2008 / 23.00元".into(),
            ..Default::default()
        };
        assert_eq!(douban_author(&item), "刘慈欣");
        let item = DoubanItem {
            abstract_: "  余华  / 作家出版社".into(),
            ..Default::default()
        };
        assert_eq!(douban_author(&item), "余华");
        let publisher = DoubanItem {
            abstract_: "重庆出版社 / 2008".into(),
            ..Default::default()
        };
        assert_eq!(douban_author(&publisher), "");
        let long = DoubanItem {
            abstract_: format!("{}/出版社", "作".repeat(41)),
            ..Default::default()
        };
        assert_eq!(douban_author(&long), "");
        assert_eq!(douban_author(&DoubanItem::default()), "");
    }

    #[test]
    fn build_douban_candidates_scores_and_notes() {
        let item = DoubanItem {
            title: "万历十五年".into(),
            url: "https://book.douban.com/subject/3/".into(),
            abstract_: "黄仁宇 / 中华书局 / 2007 / 18.00元".into(),
            rating: 8.8,
            votes: 5000,
            tags: vec!["中国史".into()],
            sections: vec!["全部".into(), "历史".into(), "社会纪实".into()],
            streak: 2,
            source: "douban".into(),
            ..Default::default()
        };
        let out = build_douban_candidates(&[item], &HashSet::new(), 2026, &HashSet::new());
        assert_eq!(out.len(), 1);
        let c = &out[0];
        assert_eq!(c.title, "万历十五年");
        assert_eq!(c.raw_title, "万历十五年");
        assert_eq!(c.author, "黄仁宇");
        assert_eq!(c.key, "万历十五年");
        assert_eq!(c.category, "历史社科");
        assert_eq!(c.family, "history");
        assert_eq!(c.source, "douban");
        assert_eq!(c.source_label, "豆瓣热榜");
        assert_eq!(c.url, "https://book.douban.com/subject/3/");
        assert_eq!(c.abstract_text, "黄仁宇 / 中华书局 / 2007 / 18.00元");
        assert_eq!(c.raw_tags, vec!["中国史"]);
        assert!(c.tags.is_empty());
        assert_eq!(c.rec_rank, 999);
        assert_eq!(c.rating, 8.8);
        assert_eq!(c.votes, 5000);
        assert_eq!(
            c.note,
            "豆瓣历史、社会纪实；★8.8（5000人评价）；连续上榜 2 个月"
        );

        let quality = ((8.8_f64 - 7.0) / 2.0).clamp(0.0, 1.0);
        let heat = ((5000_f64).log10() / 4.5).clamp(0.0, 1.0);
        let recency = ((2007_i32 - 2012) as f64 / (2026 - 2012) as f64).clamp(0.0, 1.0);
        let steady = (2.0_f64 / 4.0).clamp(0.0, 1.0) * 0.15;
        let expected = 2.0
            + 1.6 * taxonomy::family_weight("历史社科")
            + 1.2 * quality
            + 0.8 * heat
            + 0.6 * recency
            + steady;
        approx(c.score, round3(expected));
    }

    #[test]
    fn build_douban_candidates_falls_back_to_tags_and_filters() {
        let untagged = DoubanItem {
            title: "某本未知书".into(),
            abstract_: "作者 / 某出版社 / 2020".into(),
            rating: 8.5,
            votes: 500,
            tags: vec!["推理".into()],
            sections: vec!["全部".into()],
            ..Default::default()
        };
        let out = build_douban_candidates(&[untagged], &HashSet::new(), 2026, &HashSet::new());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].category, "悬疑盗墓推理");
        assert_eq!(out[0].family, "suspense");
        assert_eq!(out[0].note, "★8.5（500人评价）");

        let low_rating = DoubanItem {
            title: "万历十五年".into(),
            rating: 7.9,
            votes: 5000,
            ..Default::default()
        };
        let low_votes = DoubanItem {
            title: "人类简史".into(),
            rating: 9.0,
            votes: 199,
            ..Default::default()
        };
        let ok = DoubanItem {
            title: "万历十五年".into(),
            abstract_: "黄仁宇 / 中华书局 / 2007".into(),
            rating: 8.0,
            votes: 200,
            sections: vec!["全部".into()],
            ..Default::default()
        };
        let pool = vec![low_rating, low_votes, ok];
        assert_eq!(
            build_douban_candidates(&pool, &HashSet::new(), 2026, &HashSet::new()).len(),
            1
        );
        let excluded: HashSet<String> = ["万历十五年".to_string()].into_iter().collect();
        assert!(build_douban_candidates(&pool, &HashSet::new(), 2026, &excluded).is_empty());
        let owned: HashSet<String> = ["万历十五年".to_string()].into_iter().collect();
        assert!(build_douban_candidates(&pool, &owned, 2026, &HashSet::new()).is_empty());
    }

    #[test]
    fn load_douban_pool_reads_local_cache_offline() {
        let dir = std::env::temp_dir().join(format!(
            "dailybooks-recommender-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("douban_pool.json");

        // 文件不存在 / 解析失败 / 非数组都返回空列表。
        assert!(load_douban_pool_from(&path).is_empty());
        std::fs::write(&path, "not json").unwrap();
        assert!(load_douban_pool_from(&path).is_empty());
        std::fs::write(&path, "{\"title\": \"不是数组\"}").unwrap();
        assert!(load_douban_pool_from(&path).is_empty());

        std::fs::write(
            &path,
            serde_json::to_string(&json!([
                {"title": "万历十五年", "rating": 8.8, "votes": 5000, "sections": ["历史"], "tags": ["中国史"]}
            ]))
            .unwrap(),
        )
        .unwrap();
        let pool = load_douban_pool_from(&path);
        assert_eq!(pool.len(), 1);
        assert_eq!(pool[0].title, "万历十五年");
        assert_eq!(pool[0].rating, 8.8);
        assert_eq!(pool[0].votes, 5000);
        assert_eq!(pool[0].sections, vec!["历史"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ------------------------------------------------------------------ 端到端（内存 SQLite）

    fn seeded_conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        let library = vec![
            json!({"title": "斗破苍穹", "author": "天蚕土豆"}),
            json!({"title": "诡秘之主", "author": "爱潜水的乌贼"}),
            json!({"title": "雪中悍刀行", "author": "烽火戏诸侯"}),
            json!({"title": "剑来", "author": "烽火戏诸侯"}),
            json!({"title": "盗墓笔记", "author": "南派三叔"}),
            json!({"title": "鬼吹灯", "author": "天下霸唱"}),
            json!({"title": "围城", "author": "钱钟书"}),
            json!({"title": "平凡的世界", "author": "路遥"}),
        ];
        let hot = |title: &str, author: &str| json!({"title": title, "author": author, "language": "chinese", "rating": 5.0});
        let mut queries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        queries.insert(
            "玄幻".to_string(),
            vec![hot("大奉打更人", "卖报小郎君"), hot("完美世界", "辰东")],
        );
        queries.insert(
            "无限流".to_string(),
            vec![hot("十日终焉", "杀虫队队员"), hot("惊悚乐园", "三天两觉")],
        );
        queries.insert("悬疑".to_string(), vec![hot("沙海", "南派三叔")]);
        queries.insert("官场".to_string(), vec![hot("侯卫东官场笔记", "小桥老树")]);
        queries.insert("历史".to_string(), vec![hot("人类简史", "尤瓦尔·赫拉利")]);
        queries.insert("商业".to_string(), vec![hot("认识商业", "威廉·尼克尔斯")]);
        queries.insert(
            "推理".to_string(),
            vec![hot("恶意", "东野圭吾"), hot("罗杰疑案", "阿加莎·克里斯蒂")],
        );
        queries.insert("心理学".to_string(), vec![hot("被讨厌的勇气", "岸见一郎")]);
        queries.insert(
            "文学".to_string(),
            vec![hot("活着", "余华"), hot("围城之外", "钱钟书")],
        );
        queries.insert("科幻".to_string(), vec![hot("沙丘", "弗兰克·赫伯特")]);
        let snap = Snapshot {
            zrecommend: vec![
                json!({"title": "宿命之环", "author": "爱潜水的乌贼"}),
                json!({"title": "白夜行", "author": "东野圭吾"}),
                json!({"title": "蛤蟆先生去看心理医生", "author": "罗伯特·戴博德"}),
                json!({"title": "万历十五年", "author": "黄仁宇"}),
                json!({"title": "百年孤独", "author": "加西亚·马尔克斯"}),
                json!({"title": "三体", "author": "刘慈欣"}),
            ],
            zlib_hot_queries: queries,
            ..Default::default()
        };
        catalog::import_snapshot(&conn, &library, &[], Some(&snap)).unwrap();
        conn
    }

    fn test_opts(count: usize, explore: f64, day: &str) -> BuildOptions {
        BuildOptions {
            count,
            explore_ratio: explore,
            today: day.to_string(),
            current_year: 2026,
            zlib_base: "https://z.test".to_string(),
            // 一个空条目：让 build_with_pool 不读真实数据目录里的 douban_pool.json，
            // 等价于 Python 测试里 monkeypatch `load_douban_pool -> []`。
            douban_pool: vec![DoubanItem::default()],
            ..Default::default()
        }
    }

    #[test]
    fn build_with_pool_mixes_families_and_builds_pool() {
        let conn = seeded_conn();
        let o = test_opts(10, 0.2, "2026-01-10");
        let (books, pool) = build_with_pool(&conn, &o).unwrap();
        assert_eq!(books.len(), 10);
        let web = books.iter().filter(|b| b.family == "webnovel").count();
        let literature = books.iter().filter(|b| b.family == "literature").count();
        assert!(
            web >= 4,
            "webnovel={web}, families={:?}",
            books.iter().map(|b| &b.family).collect::<Vec<_>>()
        );
        assert!(literature <= 2, "literature={literature}");
        assert!(books.iter().all(|b| !b.family.is_empty()));
        assert!(pool.len() <= 30);
        let book_keys: HashSet<&str> = books.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(book_keys.len(), books.len());
        assert!(pool.iter().all(|b| !book_keys.contains(b.key.as_str())));
        let pool_keys: HashSet<&str> = pool.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(pool_keys.len(), pool.len());
    }

    #[test]
    fn build_with_pool_honours_count() {
        let conn = seeded_conn();
        for want in [5usize, 10] {
            let (books, _) = build_with_pool(&conn, &test_opts(want, 0.0, "2026-01-10")).unwrap();
            assert_eq!(books.len(), want);
        }
        // 夹具候选不足 20 本：允许少给，不许超出或重复。
        let (oversized, _) = build_with_pool(&conn, &test_opts(20, 0.0, "2026-01-10")).unwrap();
        assert!(!oversized.is_empty() && oversized.len() <= 20);
        let titles: HashSet<&str> = oversized.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles.len(), oversized.len());
    }

    // ------------------------------------------------------------------ v3.4 AC1：书库口味 → 推荐口味

    /// 书库 20 本男频 + 20 本诗歌：公开候选按口味排序后，男频必须占多数。
    #[test]
    fn recommendation_follows_male_orbweb_library_over_poetry() {
        let conn = memory_conn();
        let book = |title: &str, author: &str| json!({"title": title, "author": author});
        let library: Vec<Value> = (0..20)
            .map(|i| book(&format!("神墓{i}"), "辰东"))
            .chain((0..20).map(|i| book(&format!("凡人修仙传{i}"), "忘语")))
            .collect();
        // 候选池：男频（「玄幻」白名单，男频网文）+ 诗歌（「文学」白名单，诗歌散文）。
        // 白名单按分类严格匹配，两组互不串味。
        let hot = |title: &str| {
            json!({"title": title, "author": "作者", "language": "chinese", "rating": 5.0})
        };
        let male: Vec<Value> = (0..9)
            .map(|i| hot(&format!("玄幻剑道{i}")))
            .chain([hot("大奉打更人"), hot("完美世界"), hot("诡秘之主")])
            .collect();
        let poems: Vec<Value> = (0..9).map(|i| hot(&format!("诗歌精选{i}"))).collect();
        let mut queries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        queries.insert("玄幻".to_string(), male);
        queries.insert("文学".to_string(), poems);
        let snap = Snapshot {
            zlib_hot_queries: queries,
            ..Default::default()
        };
        catalog::import_snapshot(&conn, &library, &[], Some(&snap)).unwrap();

        let (books, _) = build_with_pool(&conn, &test_opts(20, 0.0, "2026-01-10")).unwrap();
        assert!(
            books.len() >= 10,
            "男频书库应能推出至少 10 本候选，实际 {} 本",
            books.len()
        );
        // 候选不足 20 本时按实际给；判据是男频必须压倒诗歌。
        let top: &[Book] = &books;
        let web = top.iter().filter(|b| b.family == "webnovel").count();
        let literature = top.iter().filter(|b| b.family == "literature").count();
        assert!(
            web >= 12 || web * 4 >= top.len() * 3,
            "男频应占多数（前 {} 本）：webnovel={web}, literature={literature}, \
             families={:?}",
            top.len(),
            top.iter().map(|b| (&b.family, b.title.as_str())).collect::<Vec<_>>()
        );
        assert!(
            web > literature,
            "书库全是男频时男频必须压过诗歌：webnovel={web}, literature={literature}"
        );
    }

    #[test]
    fn build_candidates_empty_library_returns_empty() {
        let conn = memory_conn();
        let (books, pool) = build_with_pool(&conn, &test_opts(10, 0.0, "2026-01-10")).unwrap();
        assert!(books.is_empty());
        assert!(pool.is_empty());
    }

    #[test]
    fn disliked_books_never_come_back() {
        let conn = seeded_conn();
        let o = test_opts(10, 0.2, "2026-01-10");
        feedback::set_feedback(&conn, "剑来", "dislike", "webnovel", "").unwrap();
        let (books, pool) = build_with_pool(&conn, &o).unwrap();
        assert!(!books.iter().any(|b| b.title.contains("剑来")));
        assert!(!pool.iter().any(|b| b.title.contains("剑来")));
    }

    #[test]
    fn feedback_shrinks_a_family() {
        let conn = seeded_conn();
        let o = test_opts(10, 0.2, "2026-01-10");
        let before = build_with_pool(&conn, &o)
            .unwrap()
            .0
            .iter()
            .filter(|b| b.family == "literature")
            .count();
        for title in ["围城", "平凡的世界"] {
            feedback::set_feedback(&conn, title, "dislike", "literature", "").unwrap();
        }
        let after = build_with_pool(&conn, &o)
            .unwrap()
            .0
            .iter()
            .filter(|b| b.family == "literature")
            .count();
        assert!(after <= before);
        assert_eq!(
            feedback::family_bias(&conn)
                .unwrap()
                .get("literature")
                .copied()
                .unwrap_or(1.0)
                .round(),
            1.0
        );
    }

    #[test]
    fn generate_saves_booklist_with_template_why_and_no_network() {
        let conn = seeded_conn();
        let mut o = test_opts(5, 0.0, "2026-01-10");
        let searcher =
            |_: &str| -> Vec<Value> { panic!("generate 热路径不该调用 searcher") };
        o.allow_network = true;
        o.searcher = Some(Box::new(searcher));

        let result = generate(&conn, &o).unwrap();
        assert_eq!(result.day, "2026-01-10");
        assert_eq!(result.count, 5);
        assert_eq!(result.books.len(), 5);
        assert_eq!(result.ok, None);
        assert_eq!(result.refilled, None);
        assert!(!result.pool.is_empty());
        assert!(result.pool.len() <= 15);
        assert!(result.books.iter().all(|b| !b.why.is_empty()));
        assert!(result.books.iter().all(|b| b.why_source == "template"));

        let saved = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        assert_eq!(saved.day, "2026-01-10");
        assert_eq!(saved.count, 5);
        assert_eq!(saved.books.len(), 5);
        assert_eq!(saved.pool.len(), result.pool.len());

        // 同一天重跑覆盖。
        let again = generate(&conn, &o).unwrap();
        let saved_again = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        assert_eq!(saved_again.count, again.count);
        assert_eq!(saved_again.count, 5);
    }

    #[test]
    fn generate_default_count_is_ten() {
        let conn = seeded_conn();
        let o = test_opts(0, 0.0, "2026-01-10");
        let result = generate(&conn, &o).unwrap();
        assert_eq!(result.count, 10);
        assert_eq!(result.books.len(), 10);
    }

    #[test]
    fn generate_attaches_local_ratings_from_douban_pool() {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        let snap = Snapshot {
            zrecommend: vec![json!({"title": "三体", "author": "刘慈欣"})],
            ..Default::default()
        };
        catalog::import_snapshot(&conn, &[], &[], Some(&snap)).unwrap();
        let mut o = test_opts(1, 0.0, "2026-01-10");
        o.douban_pool = vec![DoubanItem {
            title: "三体".into(),
            rating: 9.0,
            votes: 500,
            sections: vec!["全部".into()],
            tags: vec!["科幻".into()],
            ..Default::default()
        }];
        let result = generate(&conn, &o).unwrap();
        assert_eq!(result.books.len(), 1);
        let book = &result.books[0];
        assert_eq!(book.key, "三体");
        assert_eq!(book.rating, 9.0);
        assert_eq!(book.rating_scale, 5.0);
        assert_eq!(book.composite, 9.0);
        assert!(book
            .ratings
            .iter()
            .any(|r| r.source == "douban" && r.score == 9.0));
        assert!(!book.why.is_empty());
    }

    #[test]
    fn today_booklist_refills_from_pool() {
        let conn = seeded_conn();
        let mut o = test_opts(5, 0.0, "2026-01-10");
        let searcher = |_: &str| -> Vec<Value> { panic!("补足阶段不该调用 searcher") };
        o.allow_network = true;
        o.searcher = Some(Box::new(searcher));
        let generated = generate(&conn, &o).unwrap();
        let original: Vec<String> = generated.books.iter().map(|b| b.title.clone()).collect();
        let cached = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        save_booklist(&conn, "2026-01-10", &cached.books[..3], &cached.pool).unwrap();
        assert_eq!(get_booklist(&conn, "2026-01-10").unwrap().unwrap().count, 3);

        let refilled = today_booklist(&conn, Some(5), &o).unwrap();
        assert_eq!(refilled.count, 5);
        assert_eq!(refilled.books.len(), 5);
        assert_eq!(refilled.day, "2026-01-10");
        let first_three: Vec<String> = refilled
            .books
            .iter()
            .take(3)
            .map(|b| b.title.clone())
            .collect();
        assert_eq!(first_three, original[..3]);
        assert!(refilled.books[3..].iter().all(|b| !b.why.is_empty()));
        assert_eq!(get_booklist(&conn, "2026-01-10").unwrap().unwrap().count, 5);
        assert_eq!(
            get_booklist(&conn, "2026-01-10")
                .unwrap()
                .unwrap()
                .books
                .len(),
            5
        );
    }

    #[test]
    fn today_booklist_refill_handles_small_and_empty_pool() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        generate(&conn, &o).unwrap();
        let cached = get_booklist(&conn, "2026-01-10").unwrap().unwrap();

        // 池里只剩 1 本可用。
        save_booklist(&conn, "2026-01-10", &cached.books[..3], &cached.pool[..1]).unwrap();
        let refilled = today_booklist(&conn, Some(5), &o).unwrap();
        assert_eq!(refilled.count, 4);
        let titles: HashSet<&str> = refilled.books.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(titles.len(), 4);
        assert!(refilled.books[3..].iter().all(|b| !b.why.is_empty()));

        // 池为空：保持现有本数。
        save_booklist(&conn, "2026-01-10", &cached.books[..3], &[]).unwrap();
        let refilled = today_booklist(&conn, Some(5), &o).unwrap();
        assert_eq!(refilled.count, 3);
        assert_eq!(refilled.books.len(), 3);
    }

    #[test]
    fn today_booklist_skips_duplicate_pool_entries() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        generate(&conn, &o).unwrap();
        let cached = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        let mut pool = cached.pool.clone();
        pool[0].key = cached.books[0].key.clone();
        save_booklist(&conn, "2026-01-10", &cached.books[..3], &pool).unwrap();
        let refilled = today_booklist(&conn, Some(5), &o).unwrap();
        // 候选池第 1 条与书单第 1 本同 key，会被跳过；仍需补 2 本，总数 5 且 key 全部唯一。
        assert_eq!(refilled.count, 5);
        let keys: HashSet<&str> = refilled.books.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys.len(), 5);
    }

    #[test]
    fn today_booklist_returns_cache_when_enough() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        generate(&conn, &o).unwrap();
        let cached = today_booklist(&conn, Some(3), &o).unwrap();
        assert_eq!(cached.count, 5);
        assert_eq!(cached.books.len(), 5);
    }

    #[test]
    fn today_booklist_generates_when_empty() {
        let conn = seeded_conn();
        let o = test_opts(4, 0.0, "2026-01-10");
        let data = today_booklist(&conn, Some(4), &o).unwrap();
        assert_eq!(data.day, "2026-01-10");
        assert_eq!(data.count, 4);
        assert_eq!(data.books.len(), 4);
        assert!(data.books.iter().all(|b| !b.why.is_empty()));
    }

    #[test]
    fn reshuffle_keeps_liked_books() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        let generated = generate(&conn, &o).unwrap();
        let liked = generated.books[0].clone();
        feedback::set_feedback(&conn, &liked.title, "like", &liked.family, &liked.key).unwrap();
        let result = reshuffle(&conn, Some(5), &o).unwrap();
        assert_eq!(result.day, "2026-01-10");
        assert_eq!(result.count, 5);
        assert_eq!(result.books[0].key, liked.key);
        assert_eq!(result.books[0].title, liked.title);
        assert!(result.pool.is_empty());
        assert!(result.books.iter().all(|b| !b.why.is_empty()));
        let keys: HashSet<&str> = result.books.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys.len(), 5);
        let saved = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        assert_eq!(saved.books[0].key, liked.key);
    }

    #[test]
    fn reshuffle_falls_back_to_generate_and_uses_data_count() {
        // 没有任何缓存时退化为 generate。
        let empty = memory_conn();
        let o = test_opts(3, 0.0, "2026-01-10");
        let result = reshuffle(&empty, None, &o).unwrap();
        assert_eq!(result.day, "2026-01-10");
        assert_eq!(result.count, 0);
        assert!(result.books.is_empty());

        // count 为 None 且 opts.count 未设置时沿用书单本数。
        let conn = seeded_conn();
        let generated = generate(&conn, &test_opts(5, 0.0, "2026-01-10")).unwrap();
        assert_eq!(generated.count, 5);
        let o_default = test_opts(0, 0.0, "2026-01-10");
        let result = reshuffle(&conn, None, &o_default).unwrap();
        assert_eq!(result.count, 5);
    }

    #[test]
    fn refill_removes_disliked_and_refills() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        let generated = generate(&conn, &o).unwrap();
        let disliked = generated.books[0].clone();
        feedback::set_feedback(
            &conn,
            &disliked.title,
            "dislike",
            &disliked.family,
            &disliked.key,
        )
        .unwrap();
        let result = refill(&conn, None, false, &o).unwrap();
        assert_eq!(result.day, "2026-01-10");
        assert_eq!(result.count, 5);
        assert_eq!(result.books.len(), 5);
        assert_eq!(result.refilled, Some(1));
        assert!(!result.books.iter().any(|b| b.key == disliked.key));
        assert!(result.books.iter().all(|b| !b.why.is_empty()));
        let saved = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        assert_eq!(saved.count, 5);
        assert!(!saved.books.iter().any(|b| b.key == disliked.key));
    }

    #[test]
    fn refill_only_remove_skips_replacement() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        let generated = generate(&conn, &o).unwrap();
        let disliked = generated.books[0].clone();
        feedback::set_feedback(
            &conn,
            &disliked.title,
            "dislike",
            &disliked.family,
            &disliked.key,
        )
        .unwrap();
        let result = refill(&conn, None, true, &o).unwrap();
        assert_eq!(result.count, 4);
        assert_eq!(result.refilled, None);
        assert!(!result.books.iter().any(|b| b.key == disliked.key));
        assert_eq!(get_booklist(&conn, "2026-01-10").unwrap().unwrap().count, 4);
    }

    #[test]
    fn refill_when_full_returns_without_refilled_count() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        generate(&conn, &o).unwrap();
        let result = refill(&conn, Some("2026-01-10"), false, &o).unwrap();
        assert_eq!(result.count, 5);
        assert_eq!(result.refilled, None);
        assert_eq!(result.day, "2026-01-10");
    }

    #[test]
    fn refill_missing_day_falls_back_to_generate() {
        let conn = seeded_conn();
        let o = test_opts(5, 0.0, "2026-01-10");
        let result = refill(&conn, Some("1999-01-01"), false, &o).unwrap();
        assert_eq!(result.day, "2026-01-10");
        assert_eq!(result.count, 5);
    }

    #[test]
    fn load_history_reads_recent_days_only() {
        let conn = memory_conn();
        let day_a = vec![Book {
            title: "三体".into(),
            ..Default::default()
        }];
        let day_b = vec![
            Book {
                title: "三体（典藏版）".into(),
                ..Default::default()
            },
            Book {
                title: "活着".into(),
                ..Default::default()
            },
        ];
        save_booklist(&conn, "2026-01-01", &day_a, &[]).unwrap();
        save_booklist(&conn, "2026-01-10", &day_b, &[]).unwrap();
        let history = load_history(&conn, "2026-01-10", 45);
        assert_eq!(
            history.get("三体").unwrap(),
            &vec!["2026-01-10".to_string(), "2026-01-01".to_string()]
        );
        assert_eq!(
            history.get("活着").unwrap(),
            &vec!["2026-01-10".to_string()]
        );
        let recent = load_history(&conn, "2026-01-10", 3);
        assert_eq!(recent.get("三体").unwrap(), &vec!["2026-01-10".to_string()]);
        assert_eq!(recent.get("活着").unwrap(), &vec!["2026-01-10".to_string()]);
        assert!(load_history(&conn, "not-a-date", 45).is_empty());
    }

    #[test]
    fn history_lists_newest_first_and_limits() {
        let conn = memory_conn();
        save_booklist(
            &conn,
            "2026-01-08",
            &[Book {
                title: "A".into(),
                ..Default::default()
            }],
            &[],
        )
        .unwrap();
        save_booklist(
            &conn,
            "2026-01-09",
            &[
                Book {
                    title: "B".into(),
                    ..Default::default()
                },
                Book {
                    title: "C".into(),
                    ..Default::default()
                },
            ],
            &[Book {
                title: "P".into(),
                ..Default::default()
            }],
        )
        .unwrap();
        save_booklist(
            &conn,
            "2026-01-10",
            &[Book {
                title: "D".into(),
                ..Default::default()
            }],
            &[],
        )
        .unwrap();

        let all = history(&conn, 2).unwrap();
        assert_eq!(
            all.iter().map(|b| b.day.as_str()).collect::<Vec<_>>(),
            vec!["2026-01-10", "2026-01-09"]
        );
        assert_eq!(all[0].count, 1);
        assert_eq!(all[1].count, 2);
        assert_eq!(all[1].books.len(), 2);
        assert!(all[1].pool.is_empty());

        // limit 0 -> 默认 14；负数 -> 至少 1。
        assert_eq!(history(&conn, 0).unwrap().len(), 3);
        let one = history(&conn, -5).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].day, "2026-01-10");
    }

    #[test]
    fn get_booklist_handles_missing_and_malformed_payload() {
        let conn = memory_conn();
        assert!(get_booklist(&conn, "2026-01-10").unwrap().is_none());
        conn.execute(
            "INSERT INTO booklists(day, count, payload, created_at) VALUES('2026-01-10', 1, 'not json', 0)",
            [],
        )
        .unwrap();
        assert!(get_booklist(&conn, "2026-01-10").unwrap().is_none());
        conn.execute(
            "UPDATE booklists SET payload = '{\"books\": \"bad\"}' WHERE day = '2026-01-10'",
            [],
        )
        .unwrap();
        assert!(get_booklist(&conn, "2026-01-10").unwrap().is_none());
        conn.execute(
            "UPDATE booklists SET payload = '{\"day\":\"2026-01-10\",\"books\":[{\"title\":\"三体\"}]}' WHERE day = '2026-01-10'",
            [],
        )
        .unwrap();
        let data = get_booklist(&conn, "2026-01-10").unwrap().unwrap();
        assert_eq!(data.day, "2026-01-10");
        assert_eq!(data.count, 1);
        assert_eq!(data.books[0].title, "三体");
        assert!(data.pool.is_empty());
    }

    #[test]
    fn build_with_pool_uses_search_cache_for_gaps_without_network() {
        let conn = seeded_conn();
        // v3.8 AC9：搜索词由书库口味派生（图传播分最高的题材标签在前），不再写死热门词。
        let titles: Vec<String> = catalog::library_rows(&conn)
            .unwrap()
            .iter()
            .map(|row| row.title.clone())
            .collect();
        let taste_words =
            taste_search_keywords(&conn, &titles, &HashSet::new(), SEARCH_MAX_QUERIES);
        assert!(!taste_words.is_empty(), "书库有书时应能派生出搜索词");
        // v3.10 AC6：缺口家族的方向词排在口味词前面，所以测试也按同一个顺序拼。
        let mut candidates: Vec<String> = taxonomy::FAMILY_ORDER
            .iter()
            .flat_map(|family| search_genres(family).iter().map(|s| (*s).to_string()))
            .chain(taste_words)
            .collect();
        candidates.dedup();
        assert!(
            !candidates.is_empty(),
            "应有可搜索的词（缺口家族方向词 + 口味词）"
        );
        // 缺口搜索去读缓存：命中这本书后应补进候选池。
        // 书名要能被 `primary_category` 认成真实类型（否则候选会被过滤掉），
        // 也不能和书库里已有的书同键（`is_owned` 会把它当「已拥有」剔除）。
        let new_title = "系统流实录";
        let new_key = taxonomy::core_key(new_title);
        assert!(!new_key.is_empty(), "测试书名应能归一化出键：{new_key}");
        search_cache_put(
            &conn,
            &candidates[0],
            "2026-01-10",
            &[json!({
                "title": new_title,
                "author": "测试作者",
                "rating": 5.0,
                "language": "chinese"
            })],
        );
        let o = test_opts(20, 0.0, "2026-01-10");
        let (books, pool) = build_with_pool(&conn, &o).unwrap();
        let all_keys: HashSet<&str> = books
            .iter()
            .chain(pool.iter())
            .map(|b| b.key.as_str())
            .collect();
        assert!(
            all_keys.contains(new_key.as_str()),
            "派生搜索词（{}）命中缓存的书应进入候选池（实际 {} 本）：{all_keys:?}",
            candidates[0],
            books.len()
        );
        assert!(books.len() + pool.len() <= 30);
    }

    #[test]
    fn build_with_pool_uses_douban_pool_for_composite() {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        let snap = Snapshot {
            zrecommend: vec![json!({"title": "三体", "author": "刘慈欣"})],
            ..Default::default()
        };
        catalog::import_snapshot(&conn, &[], &[], Some(&snap)).unwrap();
        let mut o = test_opts(1, 0.0, "2026-01-10");
        o.douban_pool = vec![DoubanItem {
            title: "三体".into(),
            rating: 9.0,
            votes: 500,
            sections: vec!["全部".into()],
            tags: vec!["科幻".into()],
            ..Default::default()
        }];
        let (books, _pool) = build_with_pool(&conn, &o).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].key, "三体");
        approx(books[0].composite, 9.0);
    }

    // ------------------------------------------------------------------ v3.8 AC9：图传播 + 多样性

    #[test]
    fn choose_books_caps_same_author_and_subcategory() {
        let mk = |key: &str, author: &str, category: &str| Candidate {
            title: key.to_string(),
            key: key.to_string(),
            author: author.to_string(),
            category: category.to_string(),
            family: "webnovel".to_string(),
            score: 5.0,
            source: "zrec".to_string(),
            rec_rank: 999,
            ..Default::default()
        };
        let personalized = vec![
            mk("玄幻甲", "作者一", "玄幻"),
            mk("玄幻乙", "作者二", "玄幻"),
            mk("玄幻丙", "作者三", "玄幻"),
            mk("悬疑甲", "作者四", "悬疑"),
            mk("科幻甲", "作者五", "科幻"),
            mk("历史甲", "作者六", "历史"),
        ];
        let chosen = choose_books(
            &personalized,
            &[],
            &HashMap::new(),
            "2026-01-01",
            4,
            None,
            &empty_bias(),
            &empty_counts(),
        );
        assert_eq!(chosen.len(), 4, "候选够时不应触发放宽上限");
        let fantasy = chosen.iter().filter(|c| c.category == "玄幻").count();
        assert_eq!(fantasy, 2, "同一细分类型一页最多 2 本：{chosen:?}");
        let authors: HashSet<&str> = chosen.iter().map(|c| c.author.as_str()).collect();
        assert_eq!(authors.len(), 4, "同一作者一页最多 1 本");
    }

    #[test]
    fn apply_graph_scores_prefers_same_author() {
        let library = vec![BookSeed {
            title: "三体".to_string(),
            author: "刘慈欣".to_string(),
        }];
        let mk = |key: &str, title: &str, author: &str| Candidate {
            key: key.to_string(),
            title: title.to_string(),
            author: author.to_string(),
            family: "scifi".to_string(),
            score: 5.0,
            source: "zrec".to_string(),
            rec_rank: 999,
            ..Default::default()
        };
        let mut personalized = vec![
            mk("球状闪电", "球状闪电", "刘慈欣"),
            mk("活着", "活着", "余华"),
        ];
        apply_graph_scores(&library, &[], &mut personalized, &mut []);
        let same = personalized.iter().find(|c| c.key == "球状闪电").unwrap();
        let other = personalized.iter().find(|c| c.key == "活着").unwrap();
        assert!(same.score > other.score, "同作者图分应更高：{} vs {}", same.score, other.score);
        assert!(same.score <= 5.0 + 1e-9 && other.score >= 5.0 * (1.0 - GRAPH_WEIGHT) - 1e-9);
    }

    #[test]
    fn user_rating_factor_weights_up_and_down() {
        // 4–5 星加权。
        assert!(user_rating_factor(4.0) > 1.0, "4 星应加权");
        assert!(user_rating_factor(5.0) > 1.0, "5 星应加权");
        // 0–2 星降权：0 星是明确的「我打了零分」，和 1、2 星一样压。
        assert!(user_rating_factor(0.0) < 1.0, "0 星应降权");
        assert!(user_rating_factor(1.0) < 1.0, "1 星应降权");
        assert!(user_rating_factor(2.0) < 1.0, "2 星应降权");
        // 3 星中性。
        assert_eq!(user_rating_factor(3.0), 1.0, "3 星应中性");
        // 非整数按就近整数算（评分本身只允许整数，这里只是防御）。
        assert_eq!(user_rating_factor(2.5), user_rating_factor(3.0), "2.5 就近到 3 星");
    }

    #[test]
    fn apply_user_ratings_boosts_high_and_demotes_low() {
        let ratings = {
            let mut map = HashMap::new();
            map.insert(taxonomy::core_key("好书"), 5.0_f64);
            map.insert(taxonomy::core_key("烂书"), 0.0_f64);
            map
        };
        let mk = |key: &str, title: &str| Candidate {
            key: key.to_string(),
            title: title.to_string(),
            score: 5.0,
            ..Default::default()
        };
        let mut personalized = vec![
            mk(&taxonomy::core_key("好书"), "好书"),
            mk(&taxonomy::core_key("烂书"), "烂书"),
            mk(&taxonomy::core_key("未评分"), "未评分"),
        ];
        let before: Vec<f64> = personalized.iter().map(|c| c.score).collect();
        apply_user_ratings(&ratings, &mut personalized, &mut []);
        let (good, bad, unset) = (&personalized[0].score, &personalized[1].score, &personalized[2].score);
        assert!(*good > before[0], "5 星应加分：{good} vs {}", before[0]);
        assert!(*bad < before[1], "0 星应减分：{bad} vs {}", before[1]);
        assert_eq!(*unset, before[2], "未评分的书不应被加权或降权：{unset} vs {}", before[2]);

        // 空表（没有任何评分）：分数原样不动。
        let mut untouched = vec![mk("同一批", "同一批")];
        apply_user_ratings(&HashMap::new(), &mut untouched, &mut []);
        assert_eq!(untouched[0].score, 5.0);
    }

    #[test]
    fn store_user_ratings_reads_only_explicit_ratings() {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title, author, user_rating, rating_set) \
             VALUES('a', '好书', '作者一', 5.0, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO bookshelf(book_key, title, author, user_rating, rating_set) \
             VALUES('b', '零分书', '作者二', 0.0, 1)",
            [],
        )
        .unwrap();
        // 未评分：不进表（评分功能关闭 / 老数据都是这个状态）。
        conn.execute(
            "INSERT INTO bookshelf(book_key, title, author, user_rating, rating_set) \
             VALUES('c', '没打分', '作者三', 0.0, 0)",
            [],
        )
        .unwrap();
        let ratings = store_user_ratings(&conn);
        assert_eq!(ratings.len(), 2, "只应读到 2 本明确打过分：{ratings:?}");
        assert_eq!(ratings.get(&taxonomy::core_key("好书")).copied(), Some(5.0));
        assert_eq!(ratings.get(&taxonomy::core_key("零分书")).copied(), Some(0.0));
        assert!(!ratings.contains_key(&taxonomy::core_key("没打分")), "未评分不该进表");

        // 缺列的老库：返回空表而不是 panic / 报错。
        let old = Connection::open_in_memory().unwrap();
        old.execute_batch(
            "CREATE TABLE bookshelf (id INTEGER PRIMARY KEY, title TEXT NOT NULL, \
             author TEXT NOT NULL DEFAULT '');",
        )
        .unwrap();
        assert!(store_user_ratings(&old).is_empty(), "老库没有评分列时应返回空表");
    }

    #[test]
    fn taste_search_keywords_use_library_genre_tags_not_hardcoded_words() {
        let conn = Connection::open_in_memory().unwrap();
        schema::init(&conn).unwrap();
        let library: Vec<Value> = ["盗墓笔记", "鬼吹灯", "沙海", "盗墓王", "古墓迷踪"]
            .iter()
            .map(|title| json!({"title": title, "author": format!("作者{title}")}))
            .collect();
        catalog::import_snapshot(&conn, &library, &[], Some(&Snapshot::default())).unwrap();
        let titles: Vec<String> = library
            .iter()
            .map(|v| v["title"].as_str().unwrap().to_string())
            .collect();
        let words = taste_search_keywords(&conn, &titles, &HashSet::new(), 6);
        assert_eq!(words.first().map(String::as_str), Some("悬疑"), "图传播最高的是题材标签：{words:?}");
        assert!(!words.contains(&"文学".to_string()), "书库没有文学书就不该推「文学」：{words:?}");
        assert!(!words.contains(&"无限流".to_string()), "书库没有无限流就不该推「无限流」：{words:?}");
    }
}
