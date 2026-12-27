//! 共享数据模型（JSON 契约见 `docs/API.md`）。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// 多维标签的一个命中项。序列化字段与前端契约一致：`dim` / `tag` / `w`。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TagHit {
    pub dim: String,
    pub tag: String,
    pub w: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct BuyLink {
    pub name: String,
    pub url: String,
}

/// 单个来源的评分（0~10 归一后）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct RatingItem {
    pub source: String,
    #[serde(default)]
    pub label: String,
    pub score: f64,
    #[serde(default)]
    pub scale: f64,
    #[serde(default)]
    pub raw: f64,
    #[serde(default)]
    pub votes: u64,
    #[serde(default)]
    pub url: String,
}

/// 对外输出的书（今日书单 / 候选池 / 历史书单）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Book {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub source_label: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub tags: Vec<TagHit>,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub taste: f64,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub rating_scale: f64,
    #[serde(default)]
    pub composite: f64,
    #[serde(default)]
    pub votes: u64,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub why_source: String,
    #[serde(default)]
    pub zlib_url: String,
    #[serde(default)]
    pub buy_links: Vec<BuyLink>,
    #[serde(default)]
    pub meta: String,
    #[serde(default)]
    pub ratings: Vec<RatingItem>,
    /// 封面（书源 / 豆瓣 / Z-Library 提供时才有）。
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cover: String,
}

/// 内部候选：比 `Book` 多出打分中间量，供打分/排序/选择使用。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Candidate {
    pub title: String,
    #[serde(default)]
    pub raw_title: String,
    pub author: String,
    pub source: String,
    pub source_label: String,
    pub category: String,
    pub family: String,
    /// 当前分（口味打分后会更新）。
    pub score: f64,
    /// 标注前的原始分。
    #[serde(default)]
    pub base_score: f64,
    pub key: String,
    #[serde(default)]
    pub rec_rank: i64,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub votes: u64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, rename = "abstract")]
    pub abstract_text: String,
    /// 豆瓣原始标签（分类兜底用），不输出到 Book。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub raw_tags: Vec<String>,
    #[serde(default)]
    pub tags: Vec<TagHit>,
    #[serde(default)]
    pub taste: f64,
    #[serde(default)]
    pub composite: f64,
    #[serde(default)]
    pub ratings: Vec<RatingItem>,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub why_source: String,
    #[serde(default)]
    pub meta: String,
    #[serde(default)]
    pub zlib_url: String,
    #[serde(default)]
    pub buy_links: Vec<BuyLink>,
    #[serde(default)]
    pub cover: String,
}

impl Candidate {
    /// 转成对外 `Book`。`base` 为空时使用默认 Z-Library 入口。
    pub fn to_book(&self, base: Option<&str>) -> Book {
        let zlib_url = match base {
            Some(b) if !b.is_empty() => format!(
                "{}/s/{}?",
                b.trim_end_matches('/'),
                urlencoding::encode(&self.title)
            ),
            _ => crate::catalog::zlib_url_default(&self.title),
        };
        Book {
            title: self.title.clone(),
            author: self.author.clone(),
            source: self.source.clone(),
            source_label: self.source_label.clone(),
            category: self.category.clone(),
            family: self.family.clone(),
            tags: self.tags.clone(),
            key: self.key.clone(),
            taste: self.taste,
            rating: (self.rating * 10.0).round() / 10.0,
            rating_scale: if self.source == "douban" { 10.0 } else { 5.0 },
            composite: (self.composite * 100.0).round() / 100.0,
            votes: self.votes,
            note: self.note.clone(),
            why: self.why.clone(),
            why_source: self.why_source.clone(),
            zlib_url,
            buy_links: self.buy_links.clone(),
            meta: self.meta.clone(),
            ratings: self.ratings.clone(),
            cover: self.cover.clone(),
        }
    }
}

/// 原始快照（书库 + 下载历史 + Z-Recommend + 热门搜索）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Snapshot {
    #[serde(default)]
    pub captured_at: String,
    #[serde(default)]
    pub library: Vec<Value>,
    #[serde(default)]
    pub downloads: Vec<Value>,
    #[serde(default)]
    pub zrecommend: Vec<Value>,
    #[serde(default)]
    pub zlib_hot_queries: BTreeMap<String, Vec<Value>>,
}

/// 目录里的书（`catalog_books` 行）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CatalogBook {
    #[serde(default)]
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub year: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub language: String,
    #[serde(default)]
    pub extension: String,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub filesize: String,
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub origin: String,
    #[serde(default)]
    pub zlib_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CatalogSearchResult {
    pub ok: bool,
    pub total: i64,
    pub page: i64,
    pub page_size: i64,
    pub pages: i64,
    pub books: Vec<CatalogBook>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct TagCount {
    pub tag: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct FormatCount {
    pub ext: String,
    pub count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct CatalogStats {
    pub ok: bool,
    pub total: i64,
    pub by_category: BTreeMap<String, i64>,
    pub last_import_at: String,
}

/// 口味反馈行。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct FeedbackRow {
    pub title_key: String,
    #[serde(default)]
    pub title: String,
    pub verdict: String,
    #[serde(default)]
    pub family: String,
    #[serde(default)]
    pub created_at: f64,
}

/// 一条标签偏好（`tag_taste` 行）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct TagTasteRow {
    pub tag_key: String,
    pub alpha: f64,
    pub beta: f64,
}

/// 当天书单（落库 / 接口返回）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct Booklist {
    #[serde(default)]
    pub ok: Option<bool>,
    pub day: String,
    pub count: i64,
    pub books: Vec<Book>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pool: Vec<Book>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refilled: Option<i64>,
}

/// 豆瓣候选池条目（`douban_pool.json` 的一项）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct DoubanItem {
    #[serde(default)]
    pub title: String,
    /// 封面图地址（豆瓣页面里的原图；抓不到就留空）。
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "abstract")]
    pub abstract_: String,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub votes: u64,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub sections: Vec<String>,
    #[serde(default)]
    pub streak: i64,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub scale: f64,
    #[serde(default)]
    pub raw: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct BookSeed {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
}

/// 书库里带 `book_id` 的一行（v3.5 AC1：拿 id 当 Z-Recommend 的种子）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct LibrarySeedRow {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub book_id: String,
    #[serde(default)]
    pub rating: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_to_book_roundtrip() {
        let c = Candidate {
            title: "三体".into(),
            author: "刘慈欣".into(),
            source: "zrec".into(),
            source_label: "Z-推荐".into(),
            category: "科幻".into(),
            family: "scifi".into(),
            rating: 4.9,
            composite: 8.567,
            ..Default::default()
        };
        let b = c.to_book(Some("https://example.com/"));
        assert_eq!(b.rating, 4.9);
        assert_eq!(b.rating_scale, 5.0);
        assert_eq!(b.composite, 8.57);
        assert!(b.zlib_url.starts_with("https://example.com/s/"));
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v["title"], "三体");
    }
}
