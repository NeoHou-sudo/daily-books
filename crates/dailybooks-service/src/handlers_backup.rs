//! 备份 / 同步 / 导入导出 handlers。
//!
//! - `backup.local.*`：本地备份（`data_home/backups` 下的 zip 包）；
//! - `backup.webdav.*`：WebDAV 远端备份（密码存 `secrets`，绝不回传）；
//! - `export.bundle` / `import.bundle`：离线数据包导出与幂等导入。
//!
//! 恢复（本地或远端）前会先自动做一份安全备份（`manual = false`）；导入在
//! `import_bundle` 的单个 SAVEPOINT 内完成，失败整体回滚，不会改坏当前库。

use crate::{
    get_bool_or, get_i64_or, get_opt_bool, get_opt_raw_str, get_opt_str, require_str, AppService,
};
use chrono::Local;
use dailybooks_core::config::SECRET_WEBDAV_PASSWORD;
use dailybooks_net::{backup, webdav};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "backup.local.create" => backup_local_create(svc, params),
        "backup.local.list" => backup_local_list(svc),
        "backup.local.restore" => backup_local_restore(svc, params),
        "backup.local.prune" => backup_local_prune(svc, params),
        "backup.webdav.get" => webdav_get(svc),
        "backup.webdav.set" => webdav_set(svc, params),
        "backup.webdav.test" => webdav_test(svc),
        "backup.webdav.upload" => webdav_upload(svc, params),
        "backup.webdav.download" => webdav_download(svc, params),
        "backup.webdav.list" => webdav_list(svc),
        "export.bundle" => export_bundle(svc),
        "import.bundle" => import_bundle(svc, params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => crate::err(message),
    })
}

// ------------------------------------------------------------------ 路径 / 配置工具

/// 把传入的 `~/x` 展开成绝对路径；相对路径按当前工作目录解析。
fn expand_user(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if trimmed == "~" {
        return dailybooks_core::config::home_dir();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return dailybooks_core::config::home_dir().join(rest);
    }
    let path = PathBuf::from(trimmed);
    if path.is_absolute() {
        path
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(path),
            Err(_) => path,
        }
    }
}

/// 备份文件路径校验：必须存在且是普通文件；支持 `~/` 展开；拒绝 `..` 穿越。
fn resolve_backup_path(raw: &str) -> Result<PathBuf, String> {
    if raw.trim().is_empty() {
        return Err("请提供备份文件路径 path".to_string());
    }
    if raw.contains("..") {
        return Err("备份路径不能包含 ..（防止目录穿越）".to_string());
    }
    let path = expand_user(raw);
    if !path.is_absolute() {
        return Err("备份路径必须是绝对路径（或 ~/ 开头）".to_string());
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("备份路径不能包含 ..（防止目录穿越）".to_string());
    }
    let meta = std::fs::metadata(&path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            format!("备份文件不存在：{}", raw.trim())
        } else {
            format!("无法读取备份文件信息：{e}")
        }
    })?;
    if !meta.is_file() {
        return Err(format!("不是普通文件：{}", raw.trim()));
    }
    Ok(path)
}

/// 本地备份目录：`data_home/backups`。
fn backups_dir(svc: &AppService) -> PathBuf {
    svc.data_home().join("backups")
}

fn webdav_password(svc: &AppService, conn: &Connection) -> Result<Option<String>, String> {
    store::get_secret_with_key(conn, &svc.secret_key_path(), SECRET_WEBDAV_PASSWORD)
        .map_err(|e| e.to_string())
}

fn setting_str(settings: &Value, key: &str) -> String {
    settings
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn default_remote_dir() -> String {
    webdav::WebDavConfig::default().dir
}

/// 读取 WebDAV 配置（不含密码）。
fn webdav_view(conn: &Connection) -> Result<Value, String> {
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    let has_password = store::has_secret(conn, SECRET_WEBDAV_PASSWORD).map_err(|e| e.to_string())?;
    let dir = if setting_str(&settings, "webdav_dir").is_empty() {
        default_remote_dir()
    } else {
        setting_str(&settings, "webdav_dir")
    };
    Ok(json!({
        "url": setting_str(&settings, "webdav_url"),
        "username": setting_str(&settings, "webdav_username"),
        "has_password": has_password,
        "dir": dir,
        "auto_sync": settings.get("webdav_auto_sync").and_then(Value::as_bool).unwrap_or(false),
        "sync_mode": settings.get("webdav_sync_mode").and_then(Value::as_str).unwrap_or("upload"),
    }))
}

/// 读取并校验 WebDAV 配置（含从 secrets 解出的密码，仅用于本次请求）。
fn load_webdav_config(svc: &AppService, conn: &Connection) -> Result<webdav::WebDavConfig, String> {
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    let url = setting_str(&settings, "webdav_url");
    if url.is_empty() {
        return Err("还没有配置 WebDAV 地址，请先在设置里保存 WebDAV 配置".to_string());
    }
    let mut cfg = webdav::WebDavConfig {
        url,
        username: setting_str(&settings, "webdav_username"),
        password: webdav_password(svc, conn)?.unwrap_or_default(),
        dir: setting_str(&settings, "webdav_dir"),
    };
    if cfg.dir.is_empty() {
        cfg.dir = default_remote_dir();
    }
    Ok(cfg)
}

/// 是否把数据库副本打进备份包（设置 `backup_include_db`）。
fn include_db(conn: &Connection) -> Result<bool, String> {
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    Ok(settings
        .get("backup_include_db")
        .and_then(Value::as_bool)
        .unwrap_or(true))
}

/// 构造一份完整的备份数据（与导出包同构），供本地 / 远端备份使用。
fn backup_data(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    store::build_bundle_auto(&conn).map_err(|e| format!("读取当前数据失败：{e}"))
}

/// 记录一条备份历史（失败不影响备份结果）。
fn record_backup(conn: &Connection, kind: &str, path: &str, remote_path: &str, size: u64) {
    let _ = store::insert_backup(
        conn,
        &store::NewBackup {
            kind: kind.to_string(),
            path: path.to_string(),
            remote_path: remote_path.to_string(),
            size: size as i64,
            created_at: store::now_secs(),
        },
    );
}

fn backup_file_json(file: &backup::BackupFile) -> Value {
    json!({
        "path": file.path.to_string_lossy().to_string(),
        "size": file.size,
        "created_at": file.created_at,
        "kind": file.kind,
    })
}

// ------------------------------------------------------------------ 本地备份

fn backup_local_create(svc: &AppService, params: &Value) -> Result<Value, String> {
    let manual = get_bool_or(params, "manual", false)?;
    let data = backup_data(svc)?;
    let conn = svc.conn()?;
    let db_path = if include_db(&conn)? {
        Some(svc.db_path().to_path_buf())
    } else {
        None
    };
    let file = backup::create_local_backup(
        &backups_dir(svc),
        &data,
        db_path.as_deref(),
        !manual,
        Local::now(),
    )
    .map_err(|e| format!("创建本地备份失败：{e}"))?;
    record_backup(
        &conn,
        "local",
        file.path.to_string_lossy().as_ref(),
        "",
        file.size,
    );
    Ok(json!({ "ok": true, "file": backup_file_json(&file) }))
}

fn backup_local_list(svc: &AppService) -> Result<Value, String> {
    let files = backup::list_local_backups(&backups_dir(svc))
        .map_err(|e| format!("读取本地备份列表失败：{e}"))?;
    let items: Vec<Value> = files.iter().map(backup_file_json).collect();
    Ok(json!({ "ok": true, "files": items }))
}

fn backup_local_restore(svc: &AppService, params: &Value) -> Result<Value, String> {
    let raw_path = require_str(params, "path", "请提供备份文件路径 path")?;
    let path = resolve_backup_path(&raw_path)?;
    restore_backup_file(svc, &path)
}

fn backup_local_prune(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let default_days = settings
        .get("backup_keep_days")
        .and_then(Value::as_i64)
        .unwrap_or(backup::DEFAULT_KEEP_DAYS);
    let keep_days = get_i64_or(params, "keep_days", default_days)?;
    if keep_days < 0 {
        return Err("keep_days 不能是负数".to_string());
    }
    let removed =
        backup::prune_local_backups(&backups_dir(svc), keep_days, Local::now())
            .map_err(|e| format!("清理过期备份失败：{e}"))?;
    Ok(json!({ "ok": true, "removed": removed }))
}

/// 恢复一份备份文件：先做安全备份，再导入数据，db 副本写到数据目录。
fn restore_backup_file(svc: &AppService, path: &Path) -> Result<Value, String> {
    // 安全备份（manual=false，即 auto 命名）：恢复失败时仍留有当前数据的副本。
    let data = backup_data(svc)?;
    // auto = true：安全备份按自动命名 dailybooks-YYYYMMDD.zip，可被 prune 清理。
    backup::create_local_backup(
        &backups_dir(svc),
        &data,
        Some(svc.db_path()),
        true,
        Local::now(),
    )
    .map_err(|e| format!("恢复前创建安全备份失败：{e}"))?;

    let (manifest, data, db_bytes) =
        backup::read_backup(path).map_err(|e| format!("读取备份失败：{e}"))?;

    let conn = svc.conn()?;
    let counts = store::import_bundle(&conn, &data).map_err(|e| e.to_string())?;

    let (db_written, db_copy) = match db_bytes {
        Some(bytes) => {
            let target = svc.data_home().join(backup::RESTORED_DB_NAME);
            std::fs::write(&target, &bytes)
                .map_err(|e| format!("写入数据库恢复副本失败：{e}"))?;
            (true, target.to_string_lossy().to_string())
        }
        None => (false, String::new()),
    };

    Ok(json!({
        "ok": true,
        "restored": {
            "counts": counts,
            "db_written": db_written,
            "db_copy": db_copy,
            "manifest": manifest,
            "source_path": path.to_string_lossy().to_string(),
        },
    }))
}

// ------------------------------------------------------------------ WebDAV

fn webdav_get(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let config = webdav_view(&conn)?;
    Ok(json!({ "ok": true, "config": config }))
}

fn webdav_set(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    // 空串 / 缺省：保留已保存的原密码，避免前端每次保存都清空密码。
    if let Some(password) = get_opt_raw_str(params, "password")?.filter(|p| !p.is_empty()) {
        store::set_secret_with_key(&conn, &svc.secret_key_path(), SECRET_WEBDAV_PASSWORD, &password)
            .map_err(|e| format!("保存 WebDAV 密码失败：{e}"))?;
    }

    let patch = json!({
        "webdav_url": get_opt_str(params, "url")?,
        "webdav_username": get_opt_str(params, "username")?,
        "webdav_dir": get_opt_str(params, "dir")?,
        "webdav_auto_sync": get_opt_bool(params, "auto_sync")?,
        "webdav_sync_mode": get_opt_str(params, "sync_mode")?,
    });
    let settings = store::save_settings(&conn, &patch).map_err(|e| e.to_string())?;
    let config = webdav_view(&conn)?;
    Ok(json!({
        "ok": true,
        "config": config,
        "settings": settings,
    }))
}

fn webdav_test(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let cfg = load_webdav_config(svc, &conn)?;
    let info = webdav::test(&cfg)?;
    Ok(json!({
        "ok": true,
        "message": info.message,
        "dir": info.dir,
        "created": info.created,
    }))
}

fn webdav_upload(svc: &AppService, params: &Value) -> Result<Value, String> {
    let manual = get_bool_or(params, "manual", true)?;
    let conn = svc.conn()?;
    let cfg = load_webdav_config(svc, &conn)?;
    let data = backup_data(svc)?;
    let db_path = include_db(&conn)?.then(|| svc.db_path().to_path_buf());
    let file = backup::create_local_backup(
        &backups_dir(svc),
        &data,
        db_path.as_deref(),
        !manual,
        Local::now(),
    )
    .map_err(|e| format!("创建本地备份失败：{e}"))?;

    let remote = webdav::upload(&cfg, &file.path, None)?;
    record_backup(
        &conn,
        "webdav",
        file.path.to_string_lossy().as_ref(),
        remote.href.as_str(),
        remote.size,
    );
    Ok(json!({
        "ok": true,
        "remote_path": remote.href,
        "file": backup_file_json(&file),
    }))
}

fn webdav_download(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let cfg = load_webdav_config(svc, &conn)?;
    let remote_name = get_opt_str(params, "remote_name")?;
    let name = match remote_name {
        Some(name) if !name.is_empty() => name,
        _ => latest_remote_name(&cfg)?,
    };

    let dir = svc.data_home().join("webdav-downloads");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("创建下载目录失败：{e}"))?;
    let downloaded = webdav::download(&cfg, &name, &dir)?;
    let restored = restore_backup_file(svc, &downloaded)?;

    Ok(json!({
        "ok": true,
        "file": {
            "name": downloaded
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string(),
            "path": downloaded.to_string_lossy().to_string(),
            "size": std::fs::metadata(&downloaded).map(|m| m.len()).unwrap_or(0),
        },
        "restored": restored.get("restored").cloned().unwrap_or(Value::Null),
    }))
}

fn latest_remote_name(cfg: &webdav::WebDavConfig) -> Result<String, String> {
    let files = webdav::list(cfg)?;
    let mut best: Option<(i64, String)> = None;
    for file in &files {
        let ts = parse_http_date(&file.modified).unwrap_or(0);
        let better = match best {
            None => true,
            Some((current, _)) => ts > current,
        };
        if better {
            best = Some((ts, file.name.clone()));
        }
    }
    best.map(|(_, name)| name)
        .ok_or_else(|| "远端目录里还没有备份文件，请先上传一份备份".to_string())
}

fn webdav_list(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let cfg = load_webdav_config(svc, &conn)?;
    let files = webdav::list(&cfg)?;
    let items: Vec<Value> = files
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "href": f.href,
                "size": f.size,
                "modified": f.modified,
            })
        })
        .collect();
    Ok(json!({ "ok": true, "files": items }))
}

// ------------------------------------------------------------------ 导入导出

fn export_bundle(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let bundle =
        store::build_bundle_auto(&conn).map_err(|e| format!("生成离线数据包失败：{e}"))?;
    Ok(json!({
        "ok": true,
        "filename": bundle_filename(),
        "bundle": bundle,
    }))
}

fn import_bundle(svc: &AppService, params: &Value) -> Result<Value, String> {
    let value = params
        .get("bundle")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| params.clone());
    if !value.is_object() {
        return Err("参数 bundle 必须是 JSON 对象".to_string());
    }
    let conn = svc.conn()?;
    let counts =
        store::import_bundle(&conn, &value).map_err(|e| format!("导入数据包失败：{e}"))?;
    Ok(json!({ "ok": true, "counts": counts }))
}

fn bundle_filename() -> String {
    format!("daily-books-bundle-{}.json", Local::now().format("%Y%m%d"))
}

/// 解析 RFC 1123 / RFC 3339 日期串为 Unix 秒；解析不了返回 `None`。
fn parse_http_date(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() {
        return None;
    }
    chrono::DateTime::parse_from_rfc2822(t)
        .ok()
        .map(|dt| dt.timestamp())
        .or_else(|| chrono::DateTime::parse_from_rfc3339(t).ok().map(|dt| dt.timestamp()))
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(t, "%a, %d %b %Y %H:%M:%S GMT")
                .ok()
                .map(|naive| naive.and_utc().timestamp())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, MutexGuard};
    use tempfile::TempDir;

    /// 串行化测试：`AppService::new` 会改写全局环境变量 `DAILY_BOOKS_HOME`。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// 拿锁；有测试 panic 污染了锁时忽略污染继续用（锁只保护环境变量，无共享数据）。
    fn env_lock() -> MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn fresh_service() -> (TempDir, AppService) {
        let dir = TempDir::new().unwrap();
        let svc = AppService::new(Some(dir.path().to_path_buf())).expect("初始化服务");
        (dir, svc)
    }

    #[test]
    fn local_backup_create_list_restore_loop() {
        let _guard = env_lock();
        let (tmp, svc) = fresh_service();

        // 先导入一些数据，这样备份里真的有东西可恢复。
        let imported = svc.dispatch(
            "import.bundle",
            &json!({"bundle": {
                "settings": {"book_count": 3},
                "bookshelf": [{"title": "活着", "author": "余华", "format": "epub"}],
            }}),
        );
        assert_eq!(imported["ok"], true, "导入失败：{imported}");
        assert_eq!(imported["counts"]["bookshelf"], 1);

        // create -> list：手动备份应落盘并出现在列表里。
        let created = svc.dispatch("backup.local.create", &json!({"manual": true}));
        assert_eq!(created["ok"], true, "创建备份失败：{created}");
        let path = created["file"]["path"].as_str().unwrap().to_string();
        assert!(Path::new(&path).exists(), "备份文件应已落盘：{path}");
        assert_eq!(created["file"]["kind"].as_str().unwrap(), "manual");

        let listed = svc.dispatch("backup.local.list", &json!({}));
        assert_eq!(listed["ok"], true);
        let paths: Vec<&str> = listed["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["path"].as_str())
            .collect();
        assert!(
            paths.iter().any(|p| Path::new(p) == Path::new(&path)),
            "列表里应有刚创建的备份：{paths:?}"
        );

        let restored = svc.dispatch("backup.local.restore", &json!({"path": path}));
        assert_eq!(restored["ok"], true, "恢复失败：{restored}");
        // 幂等导入同一份数据：书架有 1 条被更新。
        assert_eq!(restored["restored"]["counts"]["bookshelf"], 1);
        assert_eq!(restored["restored"]["db_written"], true);
        assert!(!restored["restored"]["db_copy"].as_str().unwrap().is_empty());
        assert!(
            tmp.path().join("restored-daily-books.db").exists(),
            "数据库恢复副本应写入数据目录"
        );
        // 恢复副本与线上库是两个不同的文件，线上库不应被覆盖。
        assert!(
            std::fs::metadata(tmp.path().join("daily-books.db")).is_ok(),
            "正在使用的 daily-books.db 应仍然存在"
        );

        // 恢复前自动做的那份安全备份（manual=false，即 auto 命名 dailybooks-YYYYMMDD.zip）。
        let day = chrono::Local::now().format("%Y%m%d").to_string();
        let safety = backups_dir(&svc).join(format!("dailybooks-{day}.zip"));
        assert!(safety.exists(), "恢复前应有自动安全备份：{}", safety.display());
        let after = svc.dispatch("backup.local.list", &json!({}));
        let names: Vec<&str> = after["files"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|f| f["path"].as_str())
            .collect();
        assert!(
            names.iter().any(|p| Path::new(p) == &safety),
            "列表里应有恢复前的安全备份：{names:?}"
        );
    }

    #[test]
    fn restore_rejects_bad_paths_and_non_files() {
        let _guard = env_lock();
        let (tmp, svc) = fresh_service();

        let missing = svc.dispatch(
            "backup.local.restore",
            &json!({"path": tmp.path().join("nope.zip").to_string_lossy()}),
        );
        assert_eq!(missing["ok"], false);
        assert!(missing["error"].as_str().unwrap().contains("备份文件不存在"));

        let folder = tmp.path().join("a-folder");
        std::fs::create_dir_all(&folder).unwrap();
        let not_file = svc.dispatch(
            "backup.local.restore",
            &json!({"path": folder.to_string_lossy()}),
        );
        assert_eq!(not_file["ok"], false);
        assert!(not_file["error"].as_str().unwrap().contains("不是普通文件"));

        let traversal = svc.dispatch(
            "backup.local.restore",
            &json!({"path": "../etc/passwd"}),
        );
        assert_eq!(traversal["ok"], false);
        assert!(traversal["error"].as_str().unwrap().contains(".."));

        let no_path = svc.dispatch("backup.local.restore", &json!({}));
        assert_eq!(no_path["ok"], false);

        let not_zip = tmp.path().join("fake.zip");
        std::fs::write(&not_zip, b"not a zip").unwrap();
        let corrupt = svc.dispatch(
            "backup.local.restore",
            &json!({"path": not_zip.to_string_lossy()}),
        );
        assert_eq!(corrupt["ok"], false);
        assert!(corrupt["error"].is_string());
    }

    #[test]
    fn webdav_get_never_leaks_password_and_set_keeps_it() {
        let _guard = env_lock();
        let (_tmp, svc) = fresh_service();

        let before = svc.dispatch("backup.webdav.get", &json!({}));
        assert_eq!(before["ok"], true);
        assert_eq!(before["config"]["has_password"], false);
        assert!(before["config"].get("password").is_none(), "不该有 password 键");

        let saved = svc.dispatch(
            "backup.webdav.set",
            &json!({
                "url": "https://dav.example.com/remote",
                "username": "user",
                "password": "s3cret",
                "dir": "/daily-books/",
                "auto_sync": true,
                "sync_mode": "upload",
            }),
        );
        assert_eq!(saved["ok"], true, "{saved}");
        assert_eq!(saved["config"]["url"], "https://dav.example.com/remote");
        assert_eq!(saved["config"]["has_password"], true);
        assert!(saved["config"].get("password").is_none());
        assert!(
            !serde_json::to_string(&saved).unwrap().contains("s3cret"),
            "返回里不能出现明文密码"
        );

        // 留空密码不覆盖原值。
        let kept = svc.dispatch(
            "backup.webdav.set",
            &json!({"url": "https://dav.example.com/other", "password": ""}),
        );
        assert_eq!(kept["ok"], true, "{kept}");
        assert_eq!(kept["config"]["has_password"], true);

        let conn = svc.conn().unwrap();
        let stored = store::get_secret_with_key(&conn, &svc.secret_key_path(), SECRET_WEBDAV_PASSWORD)
            .unwrap()
            .unwrap();
        assert_eq!(stored, "s3cret", "留空应保留原密码");
        drop(conn);

        // 密码绝不落进 settings 返回值。
        let settings = svc.dispatch("settings.get", &json!({}));
        assert!(
            !serde_json::to_string(&settings).unwrap().contains("s3cret"),
            "设置返回值里不应出现明文密码"
        );
    }

    #[test]
    fn webdav_actions_fail_chinese_without_config() {
        let _guard = env_lock();
        let (_tmp, svc) = fresh_service();
        for method in ["backup.webdav.test", "backup.webdav.list", "backup.webdav.download"] {
            let res = svc.dispatch(method, &json!({}));
            assert_eq!(res["ok"], false, "{method} 未配置时应失败");
            assert!(res["error"].is_string(), "{method}: {res}");
        }
        // 上传在没配置时同样失败，且不产生本地备份目录。
        let up = svc.dispatch("backup.webdav.upload", &json!({"manual": true}));
        assert_eq!(up["ok"], false);
        assert!(!svc.data_home().join("backups").exists());
    }

    #[test]
    fn export_then_import_bundle_roundtrip() {
        let _guard = env_lock();
        let (_tmp, svc) = fresh_service();

        let exported = svc.dispatch("export.bundle", &json!({}));
        assert_eq!(exported["ok"], true);
        let bundle = exported.get("bundle").cloned().unwrap();
        assert_eq!(bundle["format"], "daily-books-bundle-v1");
        assert!(bundle.get("catalog").is_some());
        assert!(bundle.get("bookshelf").is_some());
        assert!(bundle.get("sources").is_some());
        assert!(exported["filename"].as_str().unwrap().ends_with(".json"));

        let imported = svc.dispatch("import.bundle", &json!({"bundle": bundle}));
        assert_eq!(imported["ok"], true, "{imported}");
        assert!(imported["counts"].get("bookshelf").is_some());
        assert!(imported["counts"].get("settings").is_some());

        // 幂等：同一份再导入一次不应报错。
        let again = svc.dispatch("import.bundle", &json!({"bundle": bundle}));
        assert_eq!(again["ok"], true);

        let bad = svc.dispatch("import.bundle", &json!({"bundle": [1, 2]}));
        assert_eq!(bad["ok"], false);

        // 缺省 `bundle` 时按「空导入」容错处理（不写任何数据），不算失败。
        let empty = svc.dispatch("import.bundle", &json!({}));
        assert_eq!(empty["ok"], true);
    }

    #[test]
    fn prune_reports_removed_and_rejects_negative_days() {
        let _guard = env_lock();
        let (_tmp, svc) = fresh_service();
        let bad = svc.dispatch("backup.local.prune", &json!({"keep_days": -1}));
        assert_eq!(bad["ok"], false);
        let ok = svc.dispatch("backup.local.prune", &json!({"keep_days": 7}));
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["removed"], 0);
    }
}