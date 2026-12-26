//! Daily Books v3 网络服务。
//!
//! 模块：
//! - `http` / `door` / `zlib`：HTTP 基础、Z-Library 入口发现、登录/搜索/下载
//! - `llm`：OpenAI 兼容 / Anthropic 大模型
//! - `mail`：SMTP 发信 + IMAP 收信（Magic Email 取 Z-Library 入口）
//! - `douban`：豆瓣榜单/标签抓取解析
//! - `ratings_remote`：起点 / QQ 阅读评分抓取
//! - `backup` / `webdav`：本地 `.dailybooks-backup.zip` 与 WebDAV 上传/下载

pub mod backup;
pub mod book_detail;
pub mod door;
pub mod douban;
pub mod http;
pub mod llm;
pub mod mail;
pub mod ratings_remote;
pub mod webdav;
pub mod zlib;
