//! 运行路径与配置默认值（对齐 v2 `backend/app/config.py`，并加入 v3 设置项）。
//!
//! 跨平台数据目录：
//! - Windows: `%APPDATA%\DailyBooks`
//! - macOS:   `~/Library/Application Support/DailyBooks`
//! - Linux:   `$XDG_DATA_HOME/daily-books` 或 `~/.local/share/daily-books`
//!
//! 可用环境变量 `DAILY_BOOKS_HOME` 覆盖（测试和便携模式用）。

use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "DailyBooks";
pub const APP_DIR_NAME: &str = "daily-books";
pub const DEFAULT_ZLIB_BASE: &str = "https://z-lib.by";

/// 数据目录（只计算路径，不创建；需要创建时调用 `ensure_data_home`）。
pub fn data_home() -> PathBuf {
    if let Ok(override_path) = std::env::var("DAILY_BOOKS_HOME") {
        if !override_path.trim().is_empty() {
            return PathBuf::from(shellexpand_home(&override_path));
        }
    }
    if cfg!(target_os = "windows") {
        let base = std::env::var("APPDATA").unwrap_or_else(|_| {
            home_dir()
                .join("AppData")
                .join("Roaming")
                .to_string_lossy()
                .into_owned()
        });
        PathBuf::from(base).join(APP_NAME)
    } else if cfg!(target_os = "macos") {
        home_dir()
            .join("Library")
            .join("Application Support")
            .join(APP_NAME)
    } else {
        let base = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir().join(".local").join("share"));
        base.join(APP_DIR_NAME)
    }
}

/// 返回数据目录并确保它存在。
pub fn ensure_data_home() -> std::io::Result<PathBuf> {
    let path = data_home();
    std::fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn shellexpand_home(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir().join(rest).to_string_lossy().into_owned();
    }
    raw.to_string()
}

pub fn db_path() -> PathBuf {
    data_home().join("daily-books.db")
}

pub fn key_path() -> PathBuf {
    data_home().join("secret.key")
}

pub fn backups_dir() -> PathBuf {
    data_home().join("backups")
}

pub fn douban_cache_path() -> PathBuf {
    data_home().join("douban_pool.json")
}

pub fn download_dir_from(settings: &Value) -> PathBuf {
    let chosen = settings
        .get("download_dir")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let chosen = if chosen.is_empty() {
        std::env::var("DAILY_BOOKS_DOWNLOADS").unwrap_or_default()
    } else {
        chosen
    };
    let raw = if chosen.trim().is_empty() {
        if cfg!(target_os = "windows") || cfg!(target_os = "macos") {
            home_dir().join("Downloads")
        } else if let Ok(xdg) = std::env::var("XDG_DOWNLOAD_DIR") {
            PathBuf::from(shellexpand_home(&xdg))
        } else {
            home_dir().join("Downloads")
        }
    } else {
        PathBuf::from(shellexpand_home(chosen.trim()))
    };
    ensure_dir_or_fallback(&raw, &data_home().join("downloads"))
}

/// 尽量把目录创建出来；失败（权限不足、Android 沙箱等）就退回兜底目录。
pub fn ensure_dir_or_fallback(path: &Path, fallback: &Path) -> PathBuf {
    if std::fs::create_dir_all(path).is_ok() {
        return path.to_path_buf();
    }
    if std::fs::create_dir_all(fallback).is_ok() {
        return fallback.to_path_buf();
    }
    fallback.to_path_buf()
}

/// 把文件权限尽量收到 600（Windows 上忽略）。
pub fn harden(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// 默认设置（v2 全部键 + v3 新增：TTS、阅读器、WebDAV、备份）。
pub fn default_settings() -> Value {
    json!({
        // ---- v2 ----
        "book_count": 10,
        "zlib_base": "",
        "download_dir": "",
        "format_priority": ["epub", "azw3", "mobi", "pdf", "fb2", "rtf", "docx", "txt"],
        "format_disabled": [],
        "explore_ratio": 0.2,
        "auto_refill": true,
        "theme": "warm",
        "llm_enabled": false,
        "llm_provider_id": "",
        "catalog_page_size": 24,
        // ---- v3: 阅读器 ----
        "reader_theme": "warm",          // light | sepia | dark | warm
        "reader_font_size": 18.0,
        "reader_line_height": 1.8,
        "reader_font_family": "",
        "reader_page_mode": "paged",     // paged | scroll
        // ---- v3: TTS ----
        "tts_enabled": false,
        "tts_voice": "",
        "tts_rate": 1.0,                 // 朗读倍速（0.5–2.0；v3.14 前是「词/分钟」，读取时自动换算）
        "tts_auto_next": true,
        "tts_backend": "auto",           // auto | say | sapi | spd | mock
        "tts_engine": "",                // 安卓朗读引擎包名（空 = 系统默认）
        "tts_voice_locale": "",          // 所选音色的语言区域，如 zh-CN
        // ---- v3: WebDAV ----
        "webdav_url": "",
        "webdav_username": "",
        "webdav_dir": "/daily-books/",
        "webdav_auto_sync": false,
        "webdav_sync_mode": "upload",    // upload | sync
        // ---- v3: 本地备份 ----
        "backup_enabled": true,
        "backup_keep_days": 7,
        "backup_include_db": true,
        // ---- v3: 书架 / 书源 ----
        "bookshelf_default_group": "默认",
        "source_auto_cache": true,
        "source_timeout_secs": 15,
        // ---- v3.3: Z-Library 授权与过滤 ----
        "zlib_allow_library": true,
        "zlib_allow_downloads": true,
        "zlib_record_search": false,
        "zlib_hide_cbz": false,
        "zlib_sync_done": false
    })
}

/// 可写入设置的白名单键（与 `default_settings()` 一致）。
pub const SETTING_KEYS: &[&str] = &[
    "book_count",
    "zlib_base",
    "download_dir",
    "format_priority",
    "format_disabled",
    "explore_ratio",
    "auto_refill",
    "theme",
    "llm_enabled",
    "llm_provider_id",
    "catalog_page_size",
    "reader_theme",
    "reader_font_size",
    "reader_line_height",
    "reader_font_family",
    "reader_page_mode",
    "tts_enabled",
    "tts_voice",
    "tts_rate",
    "tts_auto_next",
    "tts_backend",
    "tts_engine",
    "tts_voice_locale",
    "webdav_url",
    "webdav_username",
    "webdav_dir",
    "webdav_auto_sync",
    "webdav_sync_mode",
    "backup_enabled",
    "backup_keep_days",
    "backup_include_db",
    "bookshelf_default_group",
    "source_auto_cache",
    "source_timeout_secs",
    "zlib_allow_library",
    "zlib_allow_downloads",
    "zlib_record_search",
    "zlib_hide_cbz",
    "zlib_sync_done",
];

/// 机密键：绝不出现在任何给前端 / 备份清单的响应里。
pub const SECRET_SETTING_KEYS: &[&str] = &["admin_password_hash", "session_secret"];

/// 机密存储（`secrets` 表）里使用到的名字。
pub const SECRET_ZLIB_EMAIL: &str = "zlib_email";
pub const SECRET_ZLIB_PASSWORD: &str = "zlib_password";
pub const SECRET_WEBDAV_PASSWORD: &str = "webdav_password";
pub const SECRET_ADMIN_PASSWORD_HASH: &str = "admin_password_hash";
pub const SECRET_SESSION_SECRET: &str = "session_secret";

/// 去掉机密键，并补齐默认值。
pub fn sanitize_settings(stored: &Value) -> Value {
    let mut out = default_settings();
    if let (Some(dst), Some(src)) = (out.as_object_mut(), stored.as_object()) {
        for (k, v) in src {
            if SECRET_SETTING_KEYS.contains(&k.as_str()) {
                continue;
            }
            if SETTING_KEYS.contains(&k.as_str()) {
                dst.insert(k.clone(), v.clone());
            }
        }
    }
    out
}

/// 合并写入设置：只接受白名单键，未知键忽略；做基本类型/范围校验。
pub fn merge_settings(current: &Value, patch: &Value) -> Value {
    let mut merged = sanitize_settings(current);
    let Some(src) = patch.as_object() else {
        return merged;
    };
    let Some(dst) = merged.as_object_mut() else {
        return merged;
    };
    for (k, v) in src {
        if !SETTING_KEYS.contains(&k.as_str()) {
            continue;
        }
        if let Some(clean) = validate_value(k, v) {
            dst.insert(k.clone(), clean);
        }
    }
    merged
}

/// 白名单字段的类型 / 范围校验；不合法返回 `None`（保留原值）。
fn validate_value(key: &str, value: &Value) -> Option<Value> {
    match key {
        "book_count" => {
            let n = value.as_i64()?;
            Some(json!(n.clamp(1, 50)))
        }
        "catalog_page_size" => {
            let n = value.as_i64()?;
            Some(json!(n.clamp(6, 120)))
        }
        "explore_ratio" => {
            let f = value.as_f64()?;
            Some(json!(f.clamp(0.0, 0.5)))
        }
        "reader_font_size" => {
            let f = value.as_f64()?;
            Some(json!(f.clamp(12.0, 40.0)))
        }
        "reader_line_height" => {
            let f = value.as_f64()?;
            Some(json!(f.clamp(1.2, 3.0)))
        }
        "tts_rate" => {
            let f = value.as_f64()?;
            if !f.is_finite() {
                return None;
            }
            // v3.14：统一成倍速 0.5–2.0。旧版本存的是「词/分钟」（80–400，180 = 正常语速），
            // 大于 2.0 的值按 ÷180 换算，旧设置升级后速度不变。
            let mult = if f > 2.0 { f / 180.0 } else { f };
            Some(json!(mult.clamp(0.5, 2.0)))
        }
        "backup_keep_days" => {
            let n = value.as_i64()?;
            Some(json!(n.clamp(1, 90)))
        }
        "source_timeout_secs" => {
            let n = value.as_i64()?;
            Some(json!(n.clamp(3, 120)))
        }
        "book_count_range" => None,
        "format_priority" | "format_disabled" => {
            let arr = value.as_array()?;
            let items: Vec<Value> = arr
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| {
                    let t = s.trim().to_lowercase().trim_start_matches('.').to_string();
                    Value::String(t)
                })
                .filter(|x| !x.as_str().unwrap_or("").is_empty())
                .collect();
            Some(Value::Array(items))
        }
        "theme" | "reader_theme" | "reader_page_mode" | "tts_backend" | "webdav_sync_mode" => {
            let s = value.as_str()?;
            match key {
                "reader_theme" if !["light", "sepia", "dark", "warm"].contains(&s) => None,
                "reader_page_mode" if !["paged", "scroll"].contains(&s) => None,
                "tts_backend" if !["auto", "say", "sapi", "spd", "mock"].contains(&s) => None,
                "webdav_sync_mode" if !["upload", "sync"].contains(&s) => None,
                _ => Some(Value::String(s.to_string())),
            }
        }
        "llm_provider_id" => {
            let s = match value {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            Some(Value::String(s))
        }
        _ => match value {
            Value::Bool(_) | Value::String(_) => Some(value.clone()),
            _ => None,
        },
    }
}

/// 把设置对象转成 `Map`（方便读取）。
pub fn as_map(v: &Value) -> Option<&Map<String, Value>> {
    v.as_object()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_have_no_secrets() {
        let d = default_settings();
        for key in SECRET_SETTING_KEYS {
            assert!(d.get(*key).is_none(), "默认设置不应包含机密键 {key}");
        }
        for key in SETTING_KEYS {
            assert!(d.get(*key).is_some(), "默认设置缺少白名单键 {key}");
        }
    }

    #[test]
    fn merge_ignores_unknown_and_secret_keys() {
        let cur = default_settings();
        let merged = merge_settings(
            &cur,
            &json!({"book_count": 99, "admin_password_hash": "x", "evil": 1, "explore_ratio": 5, "theme": "dark"}),
        );
        assert_eq!(merged["book_count"], 50);
        assert_eq!(merged["explore_ratio"], 0.5);
        assert_eq!(merged["theme"], "dark");
        assert!(merged.get("admin_password_hash").is_none());
        assert!(merged.get("evil").is_none());
    }

    #[test]
    fn sanitize_drops_secret_keys_from_stored() {
        let stored = json!({"admin_password_hash": "abc", "session_secret": "s", "book_count": 7});
        let clean = sanitize_settings(&stored);
        assert_eq!(clean["book_count"], 7);
        assert!(clean.get("admin_password_hash").is_none());
        assert!(clean.get("session_secret").is_none());
    }

    #[test]
    fn data_home_honours_env_override() {
        std::env::set_var("DAILY_BOOKS_HOME", "/tmp/db-test-home");
        assert_eq!(data_home(), PathBuf::from("/tmp/db-test-home"));
        assert_eq!(db_path(), PathBuf::from("/tmp/db-test-home/daily-books.db"));
        std::env::remove_var("DAILY_BOOKS_HOME");
    }
}
