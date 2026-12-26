//! 本地备份：`.dailybooks-backup.zip`（manifest.json + data.json + 可选数据库副本）。
//!
//! - 自动备份每天一份 `dailybooks-YYYYMMDD.zip`（同日覆盖）；
//! - 手动备份 `dailybooks-manual-YYYYMMDD-HHMMSS.zip`，不参与自动清理；
//! - 只清理早于保留天数的自动备份；
//! - 读取时只按固定条目名访问 zip，不把压缩包里的路径拼到文件系统上（防 zip slip）。

use chrono::{DateTime, Duration, Local, SecondsFormat, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// 备份清单格式标识。
pub const BACKUP_FORMAT: &str = "dailybooks-backup-v1";
/// 清单版本（manifest.json 的 `version` 字段）。
pub const BACKUP_VERSION: u32 = 1;
/// 默认自动备份保留天数。
pub const DEFAULT_KEEP_DAYS: i64 = 7;

/// 固定条目名——只读写这三个名字，避免 zip slip。
pub const MANIFEST_ENTRY: &str = "manifest.json";
pub const DATA_ENTRY: &str = "data.json";
pub const DB_ENTRY: &str = "daily-books.db";
/// 恢复时数据库副本的固定文件名（绝不覆盖线上 `daily-books.db`）。
pub const RESTORED_DB_NAME: &str = "restored-daily-books.db";

/// 备份清单。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Manifest {
    /// 固定为 `dailybooks-backup-v1`。
    pub format: String,
    /// 清单版本。
    pub version: u32,
    /// 备份创建时间（RFC 3339）。
    pub created_at: String,
    /// 应用版本。
    pub app_version: String,
    /// 顶层数据计数（数组长度 / 对象键数）。
    #[serde(default)]
    pub counts: Value,
}

/// 内存中的完整备份内容。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupPayload {
    pub manifest: Manifest,
    pub data: Value,
}

/// 对外展示/列表用的备份文件信息。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackupFile {
    pub path: PathBuf,
    pub size: u64,
    /// 创建时间：Unix 秒（与前端/数据库的 `created_at` 口径一致）。
    pub created_at: f64,
    /// `auto` 或 `manual`。
    pub kind: String,
}

/// 恢复结果（数据库副本写到 `data_dir/restored-daily-books.db`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Restored {
    pub manifest: Manifest,
    pub data: Value,
    pub db_written: bool,
}

fn fmt_time(dt: &DateTime<Local>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, false)
}

fn unix_secs_of(dt: &DateTime<Local>) -> f64 {
    dt.timestamp() as f64
}

fn unix_secs_of_system_time(t: SystemTime) -> Option<f64> {
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs() as f64)
}

fn system_time_of(dt: &DateTime<Local>) -> SystemTime {
    let utc: DateTime<chrono::Utc> = (*dt).into();
    utc.into()
}

/// 计算清单里的 counts：统计 `data` 顶层每个数组的长度 / 对象的键数。
fn data_counts(data: &Value) -> Value {
    let mut counts = Map::new();
    if let Some(obj) = data.as_object() {
        for (key, value) in obj {
            match value {
                Value::Array(items) => {
                    counts.insert(key.clone(), Value::from(items.len()));
                }
                Value::Object(map) => {
                    counts.insert(key.clone(), Value::from(map.len()));
                }
                _ => {}
            }
        }
    }
    Value::Object(counts)
}

fn build_manifest(data: &Value, now: &DateTime<Local>) -> Manifest {
    Manifest {
        format: BACKUP_FORMAT.to_string(),
        version: BACKUP_VERSION,
        created_at: fmt_time(now),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        counts: data_counts(data),
    }
}

fn auto_file_name(now: &DateTime<Local>) -> String {
    format!("dailybooks-{}.zip", now.format("%Y%m%d"))
}

fn manual_file_name(now: &DateTime<Local>) -> String {
    format!(
        "dailybooks-manual-{}-{}.zip",
        now.format("%Y%m%d"),
        now.format("%H%M%S")
    )
}

/// 解析自动备份文件名里的日期；手动备份/其他文件返回 None。
fn parse_auto_date(name: &str) -> Option<chrono::NaiveDate> {
    let stem = name.strip_prefix("dailybooks-")?.strip_suffix(".zip")?;
    if stem.len() != 8 || !stem.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    chrono::NaiveDate::parse_from_str(stem, "%Y%m%d").ok()
}

/// 解析手动备份文件名里的日期时间。
fn parse_manual_datetime(name: &str) -> Option<chrono::NaiveDateTime> {
    let stem = name
        .strip_prefix("dailybooks-manual-")?
        .strip_suffix(".zip")?;
    if stem.len() != 15 || stem.as_bytes().get(8) != Some(&b'-') {
        return None;
    }
    if !stem[..8].bytes().all(|b| b.is_ascii_digit())
        || !stem[9..].bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    chrono::NaiveDateTime::parse_from_str(stem, "%Y%m%d-%H%M%S").ok()
}

fn local_from_naive(naive: chrono::NaiveDateTime) -> DateTime<Local> {
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => dt,
        chrono::LocalResult::Ambiguous(dt, _) => dt,
        chrono::LocalResult::None => DateTime::<Local>::from(std::time::UNIX_EPOCH),
    }
}

/// 根据文件名推断备份类型；不是本应用的备份文件名返回 None。
fn classify_backup_name(name: &str) -> Option<(&'static str, Option<DateTime<Local>>)> {
    if let Some(date) = parse_auto_date(name) {
        let naive = date.and_hms_opt(0, 0, 0)?;
        return Some(("auto", Some(local_from_naive(naive))));
    }
    if let Some(dt) = parse_manual_datetime(name) {
        return Some(("manual", Some(local_from_naive(dt))));
    }
    None
}

/// 创建本地备份，写完后按默认 7 天保留期清理旧的自动备份。
pub fn create_local_backup(
    dest_dir: &Path,
    data: &Value,
    db_path: Option<&Path>,
    auto: bool,
    now: DateTime<Local>,
) -> Result<BackupFile, String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("创建备份目录失败：{e}"))?;

    let file_name = if auto {
        auto_file_name(&now)
    } else {
        manual_file_name(&now)
    };
    let path = dest_dir.join(&file_name);
    let kind = if auto { "auto" } else { "manual" };
    let manifest = build_manifest(data, &now);
    let payload = BackupPayload {
        manifest: manifest.clone(),
        data: data.clone(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&payload.manifest)
        .map_err(|e| format!("序列化备份清单失败：{e}"))?;
    let data_bytes =
        serde_json::to_vec_pretty(&payload.data).map_err(|e| format!("序列化备份数据失败：{e}"))?;

    let db_bytes = match db_path {
        Some(p) => {
            let bytes = fs::read(p).map_err(|e| format!("读取数据库文件失败：{e}"))?;
            Some(bytes)
        }
        None => None,
    };

    // 先写临时文件再替换正式文件，避免中途失败留下半个 zip。
    let tmp_path = dest_dir.join(format!(".{file_name}.tmp"));
    let write_result = (|| -> Result<(), String> {
        let file = File::create(&tmp_path).map_err(|e| format!("创建备份文件失败：{e}"))?;
        let mut zip = ZipWriter::new(file);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        zip.start_file(MANIFEST_ENTRY, options)
            .map_err(|e| format!("写入 manifest.json 失败：{e}"))?;
        zip.write_all(&manifest_bytes)
            .map_err(|e| format!("写入 manifest.json 失败：{e}"))?;

        zip.start_file(DATA_ENTRY, options)
            .map_err(|e| format!("写入 data.json 失败：{e}"))?;
        zip.write_all(&data_bytes)
            .map_err(|e| format!("写入 data.json 失败：{e}"))?;

        if let Some(bytes) = &db_bytes {
            zip.start_file(DB_ENTRY, options)
                .map_err(|e| format!("写入 daily-books.db 失败：{e}"))?;
            zip.write_all(bytes)
                .map_err(|e| format!("写入 daily-books.db 失败：{e}"))?;
        }

        let mut inner = zip
            .finish()
            .map_err(|e| format!("完成备份压缩包失败：{e}"))?;
        inner
            .flush()
            .map_err(|e| format!("刷新备份文件失败：{e}"))?;
        drop(inner);
        Ok(())
    })();

    if let Err(err) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Windows 上 rename 不能覆盖已有文件；先移除旧文件再改名。
    if path.exists() {
        let _ = fs::remove_file(&path);
    }
    fs::rename(&tmp_path, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("保存备份文件失败：{e}")
    })?;

    // 把文件修改时间同步成逻辑时间，列表里显示的 created_at 与创建时一致。
    if let Ok(file) = File::options().write(true).open(&path) {
        let _ = file.set_modified(system_time_of(&now));
    }

    let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);

    // 写完立刻按默认保留期清理（只删自动备份）。
    prune_local_backups(dest_dir, DEFAULT_KEEP_DAYS, now)?;

    Ok(BackupFile {
        path,
        size,
        created_at: unix_secs_of(&now),
        kind: kind.to_string(),
    })
}

/// 只删除自动命名（`dailybooks-YYYYMMDD.zip`）且日期早于保留期的备份，返回删除数量。
///
/// 手动备份、非本应用文件、无法解析日期的文件都不会被删除。
pub fn prune_local_backups(
    dest_dir: &Path,
    keep_days: i64,
    now: DateTime<Local>,
) -> Result<usize, String> {
    if !dest_dir.exists() {
        return Ok(0);
    }
    if !dest_dir.is_dir() {
        return Err(format!("备份目录不是文件夹：{}", dest_dir.display()));
    }
    let keep_days = keep_days.max(0);
    let cutoff_date = (now - Duration::days(keep_days)).date_naive();
    let mut removed = 0usize;

    let entries = fs::read_dir(dest_dir).map_err(|e| format!("读取备份目录失败：{e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取备份目录项失败：{e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some(date) = parse_auto_date(name) else {
            continue;
        };
        if date < cutoff_date {
            fs::remove_file(&path).map_err(|e| format!("删除旧备份失败：{e}"))?;
            removed += 1;
        }
    }
    Ok(removed)
}

/// 列出目录里的本应用备份文件（自动 + 手动），按时间从新到旧排序。
pub fn list_local_backups(dir: &Path) -> Result<Vec<BackupFile>, String> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    if !dir.is_dir() {
        return Err(format!("备份目录不是文件夹：{}", dir.display()));
    }

    let mut files: Vec<(SystemTime, BackupFile)> = Vec::new();
    let entries = fs::read_dir(dir).map_err(|e| format!("读取备份目录失败：{e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取备份目录项失败：{e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let Some((kind, name_time)) = classify_backup_name(name) else {
            continue;
        };
        let meta = entry.metadata().map_err(|e| format!("读取备份文件信息失败：{e}"))?;
        let mtime = meta.modified().ok();
        let created_at = mtime
            .and_then(unix_secs_of_system_time)
            .or_else(|| name_time.map(|dt| unix_secs_of(&dt)))
            .unwrap_or(0.0);
        let sort_time = mtime.unwrap_or(SystemTime::UNIX_EPOCH);
        files.push((
            sort_time,
            BackupFile {
                path,
                size: meta.len(),
                created_at,
                kind: kind.to_string(),
            },
        ));
    }
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.path.cmp(&a.1.path)));
    Ok(files.into_iter().map(|(_, f)| f).collect())
}

fn read_known_entry(archive: &mut ZipArchive<File>, name: &str) -> Result<Option<Vec<u8>>, String> {
    match archive.by_name(name) {
        Ok(mut entry) => {
            let mut bytes = Vec::new();
            entry
                .read_to_end(&mut bytes)
                .map_err(|e| format!("读取备份条目 {name} 失败：{e}"))?;
            Ok(Some(bytes))
        }
        Err(ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(format!("读取备份条目 {name} 失败：{e}")),
    }
}

/// 读取备份包，返回 `(manifest, data, 可选数据库字节)`。
///
/// 只按固定条目名读取（`manifest.json` / `data.json` / `daily-books.db`），
/// 压缩包里的其他路径（包括 `../`）一律忽略，不会写到磁盘。
pub fn read_backup(zip_path: &Path) -> Result<(Value, Value, Option<Vec<u8>>), String> {
    let file = File::open(zip_path).map_err(|e| format!("打开备份文件失败：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("备份文件不是有效的 zip：{e}"))?;

    let manifest_bytes = read_known_entry(&mut archive, MANIFEST_ENTRY)?
        .ok_or_else(|| "备份包缺少 manifest.json".to_string())?;
    let manifest_val: Value = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("备份清单损坏：{e}"))?;
    validate_manifest(&manifest_val)?;

    let data_bytes = read_known_entry(&mut archive, DATA_ENTRY)?
        .ok_or_else(|| "备份包缺少 data.json".to_string())?;
    let data: Value =
        serde_json::from_slice(&data_bytes).map_err(|e| format!("备份数据损坏：{e}"))?;

    let db_bytes = read_known_entry(&mut archive, DB_ENTRY)?;
    Ok((manifest_val, data, db_bytes))
}

fn validate_manifest(manifest: &Value) -> Result<(), String> {
    let Some(obj) = manifest.as_object() else {
        return Err("备份清单格式不正确".to_string());
    };
    let format = obj.get("format").and_then(Value::as_str).unwrap_or("");
    if format != BACKUP_FORMAT {
        let shown = if format.is_empty() { "未知" } else { format };
        return Err(format!("不支持的备份格式：{shown}"));
    }
    if let Some(version) = obj.get("version").and_then(Value::as_u64) {
        if version > BACKUP_VERSION as u64 {
            return Err(format!(
                "备份版本过高（version {version}），当前仅支持 version {BACKUP_VERSION}"
            ));
        }
    }
    Ok(())
}

/// 读取备份包并把数据库副本写到 `data_dir/restored-daily-books.db`。
///
/// 只写固定的恢复副本文件名，不覆盖当前正在使用的 `daily-books.db`；
/// 备份里没有数据库时 `db_written = false`。
pub fn restore_to(zip_path: &Path, data_dir: &Path) -> Result<Restored, String> {
    let (manifest_val, data, db_bytes) = read_backup(zip_path)?;
    let manifest: Manifest = serde_json::from_value(manifest_val)
        .map_err(|e| format!("备份清单字段不完整：{e}"))?;

    let mut db_written = false;
    if let Some(bytes) = db_bytes {
        fs::create_dir_all(data_dir).map_err(|e| format!("创建恢复目录失败：{e}"))?;
        let target = data_dir.join(RESTORED_DB_NAME);
        fs::write(&target, &bytes).map_err(|e| format!("写入数据库恢复副本失败：{e}"))?;
        db_written = true;
    }

    Ok(Restored {
        manifest,
        data,
        db_written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tempfile::TempDir;

    fn fixed_now() -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 1, 10, 12, 34, 56)
            .single()
            .unwrap()
    }

    fn sample_data() -> Value {
        json!({
            "bookshelf": [{"book_key": "a"}, {"book_key": "b"}],
            "feedback": [{"title": "书"}],
            "settings": {"theme": "dark", "book_count": 10},
            "updated_at": 123
        })
    }

    #[test]
    fn create_auto_backup_contents_and_name() {
        let dir = TempDir::new().unwrap();
        let db_file = dir.path().join("daily-books.db");
        fs::write(&db_file, b"fake-sqlite-bytes").unwrap();
        let backups = dir.path().join("backups");
        let now = fixed_now();

        let file = create_local_backup(&backups, &sample_data(), Some(&db_file), true, now).unwrap();
        assert_eq!(file.path.file_name().unwrap().to_str().unwrap(), "dailybooks-20260110.zip");
        assert_eq!(file.kind, "auto");
        assert!(file.size > 0);
        assert_eq!(file.path.metadata().unwrap().len(), file.size);
        assert_eq!(file.created_at, unix_secs_of(&now));
        assert!(file.path.exists());

        // 回读 zip：三个条目都在，清单与数据正确。
        let (manifest, data, db) = read_backup(&file.path).unwrap();
        assert_eq!(manifest["format"], BACKUP_FORMAT);
        assert_eq!(manifest["version"], BACKUP_VERSION);
        assert_eq!(manifest["created_at"], fmt_time(&now));
        assert_eq!(manifest["app_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(manifest["counts"]["bookshelf"], 2);
        assert_eq!(manifest["counts"]["feedback"], 1);
        assert_eq!(manifest["counts"]["settings"], 2);
        assert_eq!(data, sample_data());
        assert_eq!(db.as_deref(), Some(&b"fake-sqlite-bytes"[..]));
    }

    #[test]
    fn auto_same_day_overwrites() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        let now = fixed_now();
        let first = create_local_backup(&backups, &json!({"n": 1}), None, true, now).unwrap();
        let later = now + Duration::hours(3);
        let second = create_local_backup(&backups, &json!({"n": 2}), None, true, later).unwrap();
        assert_eq!(first.path, second.path);
        assert_eq!(list_local_backups(&backups).unwrap().len(), 1);
        let (_, data, db) = read_backup(&second.path).unwrap();
        assert_eq!(data["n"], 2);
        assert!(db.is_none());
    }

    #[test]
    fn manual_backup_name_and_kind() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        let now = fixed_now();
        let file = create_local_backup(&backups, &sample_data(), None, false, now).unwrap();
        assert_eq!(
            file.path.file_name().unwrap().to_str().unwrap(),
            "dailybooks-manual-20260110-123456.zip"
        );
        assert_eq!(file.kind, "manual");
        let files = list_local_backups(&backups).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].kind, "manual");
        assert_eq!(files[0].path, file.path);
    }

    #[test]
    fn list_missing_dir_is_empty_and_sorted_newest_first() {
        let dir = TempDir::new().unwrap();
        assert!(list_local_backups(&dir.path().join("nope")).unwrap().is_empty());

        let backups = dir.path().join("backups");
        fs::create_dir_all(&backups).unwrap();
        for (name, content) in [
            ("dailybooks-20260101.zip", "old"),
            ("dailybooks-20260109.zip", "new"),
            ("dailybooks-manual-20260105-080000.zip", "manual"),
            ("random.zip", "ignore"),
            ("notes.txt", "ignore"),
        ] {
            fs::write(backups.join(name), content).unwrap();
        }
        // 用不同 mtime 显式排序：手动备份最新。
        let set_mtime = |name: &str, y: i32, m: u32, d: u32| {
            let f = File::options().write(true).open(backups.join(name)).unwrap();
            let dt = Local.with_ymd_and_hms(y, m, d, 0, 0, 0).single().unwrap();
            f.set_modified(system_time_of(&dt)).unwrap();
        };
        set_mtime("dailybooks-20260101.zip", 2026, 1, 1);
        set_mtime("dailybooks-20260109.zip", 2026, 1, 9);
        set_mtime("dailybooks-manual-20260105-080000.zip", 2026, 1, 12);

        let files = list_local_backups(&backups).unwrap();
        let names: Vec<_> = files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "dailybooks-manual-20260105-080000.zip",
                "dailybooks-20260109.zip",
                "dailybooks-20260101.zip",
            ]
        );
        assert_eq!(files[0].kind, "manual");
        assert_eq!(files[1].kind, "auto");
    }

    #[test]
    fn prune_only_removes_old_auto_backups() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        fs::create_dir_all(&backups).unwrap();
        for name in [
            "dailybooks-20251201.zip",          // 40 天前 -> 删除
            "dailybooks-20260101.zip",          // 9 天前 -> 删除
            "dailybooks-20260103.zip",          // 恰好在 7 天边界 -> 保留
            "dailybooks-20260109.zip",          // 最近 -> 保留
            "dailybooks-manual-20251201-000000.zip", // 手动 -> 永不删
            "dailybooks-20260110.zip.tmp",      // 非 zip -> 保留
            "dailybooks-notadate.zip",          // 非自动命名 -> 保留
            "other.zip",                        // 非本应用 -> 保留
        ] {
            fs::write(backups.join(name), "x").unwrap();
        }
        let removed = prune_local_backups(&backups, 7, fixed_now()).unwrap();
        assert_eq!(removed, 2);
        assert!(!backups.join("dailybooks-20251201.zip").exists());
        assert!(!backups.join("dailybooks-20260101.zip").exists());
        for keep in [
            "dailybooks-20260103.zip",
            "dailybooks-20260109.zip",
            "dailybooks-manual-20251201-000000.zip",
            "dailybooks-20260110.zip.tmp",
            "dailybooks-notadate.zip",
            "other.zip",
        ] {
            assert!(backups.join(keep).exists(), "应该保留 {keep}");
        }
        assert_eq!(prune_local_backups(&dir.path().join("missing"), 7, fixed_now()).unwrap(), 0);
    }

    #[test]
    fn create_triggers_default_prune() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        fs::create_dir_all(&backups).unwrap();
        fs::write(backups.join("dailybooks-20251201.zip"), "old").unwrap();
        fs::write(backups.join("dailybooks-manual-20251201-000000.zip"), "manual").unwrap();
        create_local_backup(&backups, &json!({}), None, true, fixed_now()).unwrap();
        assert!(!backups.join("dailybooks-20251201.zip").exists());
        assert!(backups.join("dailybooks-manual-20251201-000000.zip").exists());
        assert!(backups.join("dailybooks-20260110.zip").exists());
    }

    #[test]
    fn restore_writes_fixed_db_copy_without_touching_online_db() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        let source_db = dir.path().join("source.db");
        fs::write(&source_db, b"backup-db").unwrap();
        let file = create_local_backup(
            &backups,
            &sample_data(),
            Some(&source_db),
            false,
            fixed_now(),
        )
        .unwrap();

        let data_dir = dir.path().join("data");
        fs::create_dir_all(&data_dir).unwrap();
        fs::write(data_dir.join("daily-books.db"), b"online-db").unwrap();

        let restored = restore_to(&file.path, &data_dir).unwrap();
        assert!(restored.db_written);
        assert_eq!(restored.data, sample_data());
        assert_eq!(restored.manifest.format, BACKUP_FORMAT);
        assert_eq!(restored.manifest.created_at, fmt_time(&fixed_now()));
        assert_eq!(fs::read(data_dir.join(RESTORED_DB_NAME)).unwrap(), b"backup-db");
        assert_eq!(fs::read(data_dir.join("daily-books.db")).unwrap(), b"online-db");
    }

    #[test]
    fn restore_without_db_leaves_db_untouched() {
        let dir = TempDir::new().unwrap();
        let backups = dir.path().join("backups");
        let file = create_local_backup(&backups, &json!({"ok": true}), None, false, fixed_now()).unwrap();
        let data_dir = dir.path().join("data");
        let restored = restore_to(&file.path, &data_dir).unwrap();
        assert!(!restored.db_written);
        assert!(!data_dir.join(RESTORED_DB_NAME).exists());
        assert_eq!(restored.data["ok"], true);
    }

    #[test]
    fn zip_slip_entries_are_ignored_and_never_extracted() {
        let dir = TempDir::new().unwrap();
        let zip_path = dir.path().join("evil.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zip.start_file("../evil.txt", opts).unwrap();
            zip.write_all(b"pwned").unwrap();
            zip.start_file("../../manifest.json", opts).unwrap();
            zip.write_all(br#"{"format":"dailybooks-backup-v1","version":1}"#).unwrap();
            zip.finish().unwrap();
        }
        // 缺少真正的 manifest.json / data.json -> 拒绝。
        assert!(read_backup(&zip_path).is_err());
        let data_dir = dir.path().join("data");
        assert!(restore_to(&zip_path, &data_dir).is_err());
        assert!(!dir.path().join("evil.txt").exists());
        assert!(!data_dir.join("evil.txt").exists());

        // 合法备份里夹带恶意条目：只读取固定条目，恶意路径不被写出。
        let good_dir = dir.path().join("good");
        let good = create_local_backup(
            &good_dir,
            &json!({"hello": "world"}),
            None,
            false,
            fixed_now(),
        )
        .unwrap();
        let mixed = dir.path().join("mixed.zip");
        {
            let f = File::create(&mixed).unwrap();
            let mut zip = ZipWriter::new(f);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
            zip.start_file("../escape.txt", opts).unwrap();
            zip.write_all(b"nope").unwrap();
            let (m, d, _) = read_backup(&good.path).unwrap();
            zip.start_file(MANIFEST_ENTRY, opts).unwrap();
            zip.write_all(&serde_json::to_vec(&m).unwrap()).unwrap();
            zip.start_file(DATA_ENTRY, opts).unwrap();
            zip.write_all(&serde_json::to_vec(&d).unwrap()).unwrap();
            zip.finish().unwrap();
        }
        let out_dir = dir.path().join("out");
        let restored = restore_to(&mixed, &out_dir).unwrap();
        assert_eq!(restored.data["hello"], "world");
        assert!(!out_dir.join("escape.txt").exists());
        assert!(!dir.path().join("escape.txt").exists());
    }

    #[test]
    fn corrupt_and_unsupported_backups_are_rejected() {
        let dir = TempDir::new().unwrap();
        let bad = dir.path().join("bad.zip");
        fs::write(&bad, b"not a zip").unwrap();
        assert!(read_backup(&bad).is_err());

        let zip_path = dir.path().join("future.zip");
        {
            let f = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zip.start_file(MANIFEST_ENTRY, opts).unwrap();
            let future = json!({
                "format": BACKUP_FORMAT, "version": BACKUP_VERSION + 1,
                "created_at": "x", "app_version": "9", "counts": {}
            });
            zip.write_all(&serde_json::to_vec(&future).unwrap()).unwrap();
            zip.start_file(DATA_ENTRY, opts).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
        }
        let err = read_backup(&zip_path).unwrap_err();
        assert!(err.contains("版本过高"), "err={err}");

        let wrong_format = dir.path().join("wrong.zip");
        {
            let f = File::create(&wrong_format).unwrap();
            let mut zip = ZipWriter::new(f);
            let opts = SimpleFileOptions::default();
            zip.start_file(MANIFEST_ENTRY, opts).unwrap();
            zip.write_all(br#"{"format":"other-v1","version":1}"#).unwrap();
            zip.start_file(DATA_ENTRY, opts).unwrap();
            zip.write_all(b"{}").unwrap();
            zip.finish().unwrap();
        }
        assert!(read_backup(&wrong_format).unwrap_err().contains("不支持的备份格式"));
    }

    #[test]
    fn missing_db_path_errors() {
        let dir = TempDir::new().unwrap();
        let err = create_local_backup(
            &dir.path().join("backups"),
            &json!({}),
            Some(&dir.path().join("missing.db")),
            true,
            fixed_now(),
        )
        .unwrap_err();
        assert!(err.contains("读取数据库文件失败"), "err={err}");
        // 失败不应留下临时文件。
        let leftovers: Vec<_> = fs::read_dir(dir.path().join("backups"))
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(leftovers.is_empty());
    }
}
