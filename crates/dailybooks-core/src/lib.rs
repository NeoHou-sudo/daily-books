//! Daily Books v3 核心库。
//!
//! 纯算法与数据模型（不包含网络 / 进程 / UI）。数据库相关函数接收
//! `&rusqlite::Connection`，方便测试与多端复用。

pub mod catalog;
pub mod config;
pub mod epub;
pub mod feedback;
pub mod mobi_convert;
pub mod model;
pub mod ratings;
pub mod recommender;
pub mod schema;
pub mod tags;
pub mod taste;
pub mod taste_graph;
pub mod taxonomy;

pub use epub::{CoverImage, EpubMeta, read_epub_meta, read_epub_meta_path};
pub use model::*;
