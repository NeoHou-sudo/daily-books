//! 大模型 provider、邮箱账号、下载历史三张表的读写。

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::crypto;
use crate::{now_secs, StoreError, StoreResult};

fn default_kind() -> String {
    "openai".to_string()
}

fn default_true() -> bool {
    true
}

fn default_smtp_port() -> i64 {
    465
}

fn default_imap_port() -> i64 {
    993
}

// ------------------------------------------------------------------ 大模型 provider

/// 对外展示的 LLM provider（不含明文密钥）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LlmProvider {
    pub id: i64,
    pub name: String,
    pub kind: String,
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
    pub has_key: bool,
    pub key_mask: String,
}

/// 新建 / 更新 provider 的入参。`api_key` 为空串表示保留原密钥。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LlmProviderInput {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for LlmProviderInput {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            kind: default_kind(),
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            enabled: true,
        }
    }
}

fn provider_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, String, String, String, String, i64, Option<Vec<u8>>)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn public_provider(
    id: i64,
    name: String,
    kind: String,
    base_url: String,
    model: String,
    enabled: i64,
    key_enc: Option<Vec<u8>>,
) -> LlmProvider {
    let has_key = key_enc.as_ref().map(|b| !b.is_empty()).unwrap_or(false);
    // 展示用：密钥损坏/密钥文件丢失时不拖垮列表，只是脱敏串留空；真正取密钥时会报错。
    let key_mask = if has_key {
        key_enc
            .as_deref()
            .and_then(|blob| crypto::decrypt(blob).ok())
            .map(|plain| crypto::mask(&plain))
            .unwrap_or_default()
    } else {
        String::new()
    };
    LlmProvider {
        id,
        name,
        kind,
        base_url,
        model,
        enabled: enabled != 0,
        has_key,
        key_mask,
    }
}

/// 全部 LLM provider（按 id 升序）；只返回 `has_key` / `key_mask`，不泄露明文。
pub fn list_providers(conn: &Connection) -> StoreResult<Vec<LlmProvider>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, base_url, model, enabled, key_enc \
         FROM llm_providers ORDER BY id",
    )?;
    let rows = stmt.query_map([], provider_from_row)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, kind, base_url, model, enabled, key_enc) = row?;
        out.push(public_provider(id, name, kind, base_url, model, enabled, key_enc));
    }
    Ok(out)
}

/// 单个 provider（对外视图）。
pub fn get_provider(conn: &Connection, id: i64) -> StoreResult<Option<LlmProvider>> {
    let row = conn
        .query_row(
            "SELECT id, name, kind, base_url, model, enabled, key_enc \
             FROM llm_providers WHERE id = ?1",
            [id],
            provider_from_row,
        )
        .optional()?;
    Ok(row.map(|(id, name, kind, base_url, model, enabled, key_enc)| {
        public_provider(id, name, kind, base_url, model, enabled, key_enc)
    }))
}

/// 读取并解密单个 provider 的 API Key；没有密钥或 provider 不存在时返回 `None`。
pub fn get_provider_key(conn: &Connection, id: i64) -> StoreResult<Option<String>> {
    let key_enc: Option<Option<Vec<u8>>> = conn
        .query_row(
            "SELECT key_enc FROM llm_providers WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    match key_enc {
        None => Ok(None),
        Some(None) => Ok(None),
        Some(Some(blob)) if blob.is_empty() => Ok(None),
        Some(Some(blob)) => crypto::decrypt(&blob).map(Some),
    }
}

/// 新建或更新 provider（`input.id` 有值则更新，否则新建）。返回 provider id。
///
/// `api_key` 为空串时保留原密钥；`base_url` 会去掉尾部斜杠。
pub fn save_provider(conn: &Connection, input: &LlmProviderInput) -> StoreResult<i64> {
    let name = input.name.trim();
    let kind = {
        let k = input.kind.trim();
        if k.is_empty() {
            "openai"
        } else {
            k
        }
    };
    let base_url = input.base_url.trim().trim_end_matches('/');
    let model = input.model.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("provider 名称不能为空".to_string()));
    }
    if base_url.is_empty() {
        return Err(StoreError::Invalid("base_url 不能为空".to_string()));
    }
    if model.is_empty() {
        return Err(StoreError::Invalid("model 不能为空".to_string()));
    }
    let enabled = if input.enabled { 1 } else { 0 };
    let api_key = input.api_key.trim();
    let new_key_enc = if api_key.is_empty() {
        None
    } else {
        Some(crypto::encrypt(api_key)?)
    };

    match input.id {
        Some(id) => {
            let exists: Option<i64> = conn
                .query_row("SELECT id FROM llm_providers WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::NotFound(format!("没有这个大模型配置（id={id}）")));
            }
            conn.execute(
                "UPDATE llm_providers SET name = ?1, kind = ?2, base_url = ?3, model = ?4, \
                 enabled = ?5 WHERE id = ?6",
                params![name, kind, base_url, model, enabled, id],
            )?;
            if let Some(blob) = new_key_enc {
                conn.execute(
                    "UPDATE llm_providers SET key_enc = ?1 WHERE id = ?2",
                    params![blob, id],
                )?;
            }
            Ok(id)
        }
        None => {
            conn.execute(
                "INSERT INTO llm_providers(name, kind, base_url, model, key_enc, enabled, created_at) \
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![name, kind, base_url, model, new_key_enc, enabled, now_secs()],
            )?;
            Ok(conn.last_insert_rowid())
        }
    }
}

/// 单独切换启用状态；id 不存在时报错。
pub fn toggle_provider(conn: &Connection, id: i64, enabled: bool) -> StoreResult<()> {
    let affected = conn.execute(
        "UPDATE llm_providers SET enabled = ?1 WHERE id = ?2",
        params![if enabled { 1 } else { 0 }, id],
    )?;
    if affected == 0 {
        return Err(StoreError::NotFound(format!("没有这个大模型配置（id={id}）")));
    }
    Ok(())
}

/// 删除 provider（连同其加密密钥）；返回是否删掉了已有行。
pub fn delete_provider(conn: &Connection, id: i64) -> StoreResult<bool> {
    let affected = conn.execute("DELETE FROM llm_providers WHERE id = ?1", [id])?;
    Ok(affected > 0)
}

// ------------------------------------------------------------------ 邮箱账号

/// 对外展示的邮箱账号（不含密码，只给 `has_password`）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MailAccount {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub smtp_host: String,
    pub smtp_port: i64,
    pub imap_host: String,
    pub imap_port: i64,
    pub use_ssl: bool,
    pub has_password: bool,
}

/// 新建 / 更新邮箱账号的入参。`password` 为空串表示保留原密码。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailAccountInput {
    #[serde(default)]
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub smtp_host: String,
    #[serde(default = "default_smtp_port")]
    pub smtp_port: i64,
    #[serde(default)]
    pub imap_host: String,
    #[serde(default = "default_imap_port")]
    pub imap_port: i64,
    #[serde(default)]
    pub password: String,
    #[serde(default = "default_true")]
    pub use_ssl: bool,
}

impl Default for MailAccountInput {
    fn default() -> Self {
        Self {
            id: None,
            name: String::new(),
            email: String::new(),
            smtp_host: String::new(),
            smtp_port: default_smtp_port(),
            imap_host: String::new(),
            imap_port: default_imap_port(),
            password: String::new(),
            use_ssl: true,
        }
    }
}

fn mail_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, String, String, String, i64, String, i64, i64, i64)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    ))
}

fn mail_public(
    id: i64,
    name: String,
    email: String,
    smtp_host: String,
    smtp_port: i64,
    imap_host: String,
    imap_port: i64,
    use_ssl: i64,
    has_password: i64,
) -> MailAccount {
    MailAccount {
        id,
        name,
        email,
        smtp_host,
        smtp_port,
        imap_host,
        imap_port,
        use_ssl: use_ssl != 0,
        has_password: has_password != 0,
    }
}

const MAIL_COLUMNS: &str = "id, name, email, smtp_host, smtp_port, imap_host, imap_port, use_ssl, \
     CASE WHEN password_enc IS NOT NULL AND length(password_enc) > 0 THEN 1 ELSE 0 END";

/// 全部邮箱账号（按 id 升序），只返回 `has_password`，绝不返回密码。
pub fn list_mail_accounts(conn: &Connection) -> StoreResult<Vec<MailAccount>> {
    let sql = format!("SELECT {MAIL_COLUMNS} FROM mail_accounts ORDER BY id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], mail_row)?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, email, sh, sp, ih, ip, ssl, has_pw) = row?;
        out.push(mail_public(id, name, email, sh, sp, ih, ip, ssl, has_pw));
    }
    Ok(out)
}

/// 单个邮箱账号（对外视图）。
pub fn get_mail_account(conn: &Connection, id: i64) -> StoreResult<Option<MailAccount>> {
    let sql = format!("SELECT {MAIL_COLUMNS} FROM mail_accounts WHERE id = ?1");
    let row = conn.query_row(&sql, [id], mail_row).optional()?;
    Ok(row.map(|(id, name, email, sh, sp, ih, ip, ssl, has_pw)| {
        mail_public(id, name, email, sh, sp, ih, ip, ssl, has_pw)
    }))
}

/// 读取并解密邮箱密码；账号不存在或没存密码时返回 `None`。
pub fn get_mail_password(conn: &Connection, id: i64) -> StoreResult<Option<String>> {
    let enc: Option<Option<Vec<u8>>> = conn
        .query_row(
            "SELECT password_enc FROM mail_accounts WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    match enc {
        None => Ok(None),
        Some(None) => Ok(None),
        Some(Some(blob)) if blob.is_empty() => Ok(None),
        Some(Some(blob)) => crypto::decrypt(&blob).map(Some),
    }
}

/// 新增或更新邮箱账号。返回账号 id。
///
/// - `id` 有值：按 id 更新；
/// - `id` 为空：按邮箱地址（不区分大小写）判重，已存在就更新；
/// - `password` 为空串：更新时保留原密码；新建时必须填写密码或授权码。
pub fn save_mail_account(conn: &Connection, input: &MailAccountInput) -> StoreResult<i64> {
    let name = input.name.trim();
    let email = input.email.trim();
    let smtp_host = input.smtp_host.trim();
    let imap_host = input.imap_host.trim();
    if name.is_empty() {
        return Err(StoreError::Invalid("邮箱账号名称不能为空".to_string()));
    }
    if email.is_empty() {
        return Err(StoreError::Invalid("邮箱地址不能为空".to_string()));
    }
    if smtp_host.is_empty() || imap_host.is_empty() {
        return Err(StoreError::Invalid("SMTP / IMAP 服务器不能为空".to_string()));
    }
    if !(1..=65535).contains(&input.smtp_port) || !(1..=65535).contains(&input.imap_port) {
        return Err(StoreError::Invalid("端口必须在 1~65535 之间".to_string()));
    }
    let use_ssl = if input.use_ssl { 1 } else { 0 };
    let new_password_enc = if input.password.is_empty() {
        None
    } else {
        Some(crypto::encrypt(&input.password)?)
    };

    // 先确定要更新哪一行：显式 id 优先，否则按邮箱地址判重。
    let existing_id: Option<i64> = match input.id {
        Some(id) => {
            let found: Option<i64> = conn
                .query_row("SELECT id FROM mail_accounts WHERE id = ?1", [id], |r| r.get(0))
                .optional()?;
            if found.is_none() {
                return Err(StoreError::NotFound(format!("没有这个邮箱账号（id={id}）")));
            }
            Some(id)
        }
        None => conn
            .query_row(
                "SELECT id FROM mail_accounts WHERE lower(email) = lower(?1) ORDER BY id LIMIT 1",
                [email],
                |r| r.get(0),
            )
            .optional()?,
    };

    match existing_id {
        Some(id) => {
            conn.execute(
                "UPDATE mail_accounts SET name = ?1, email = ?2, smtp_host = ?3, smtp_port = ?4, \
                 imap_host = ?5, imap_port = ?6, use_ssl = ?7 WHERE id = ?8",
                params![
                    name,
                    email,
                    smtp_host,
                    input.smtp_port,
                    imap_host,
                    input.imap_port,
                    use_ssl,
                    id
                ],
            )?;
            if let Some(blob) = new_password_enc {
                conn.execute(
                    "UPDATE mail_accounts SET password_enc = ?1 WHERE id = ?2",
                    params![blob, id],
                )?;
            }
            Ok(id)
        }
        None => {
            let Some(password_enc) = new_password_enc else {
                return Err(StoreError::Invalid(
                    "新建邮箱账号要填写密码或授权码".to_string(),
                ));
            };
            conn.execute(
                "INSERT INTO mail_accounts(name, email, smtp_host, smtp_port, imap_host, \
                 imap_port, use_ssl, password_enc, created_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    name,
                    email,
                    smtp_host,
                    input.smtp_port,
                    imap_host,
                    input.imap_port,
                    use_ssl,
                    password_enc,
                    now_secs()
                ],
            )?;
            Ok(conn.last_insert_rowid())
        }
    }
}

/// 删除邮箱账号；返回是否删掉了已有行。
pub fn delete_mail_account(conn: &Connection, id: i64) -> StoreResult<bool> {
    let affected = conn.execute("DELETE FROM mail_accounts WHERE id = ?1", [id])?;
    Ok(affected > 0)
}

// ------------------------------------------------------------------ 下载记录

/// 写入一条下载记录所需的字段（对齐 `downloads` 表）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NewDownload {
    #[serde(default)]
    pub job_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub ext: String,
    #[serde(default)]
    pub rating: f64,
    #[serde(default)]
    pub size: i64,
    /// 作者（下载卡片带上，书架与推荐流复用）。
    #[serde(default)]
    pub author: String,
    /// 封皮地址（搜索 / 书库卡片带过来；没有封皮时留空，不编造）。
    #[serde(default)]
    pub cover: String,
    #[serde(default)]
    pub error: String,
    /// Unix 秒；为 0 时自动填当前时间。
    #[serde(default)]
    pub created_at: f64,
}

/// `downloads` 表的一行。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DownloadRecord {
    pub id: i64,
    pub job_id: String,
    pub title: String,
    pub ok: bool,
    pub file: String,
    pub ext: String,
    pub rating: f64,
    pub size: i64,
    pub author: String,
    pub cover: String,
    pub error: String,
    pub created_at: f64,
}

/// 插入一条下载记录，返回自增 id。
pub fn insert_download(conn: &Connection, item: &NewDownload) -> StoreResult<i64> {
    let created_at = if item.created_at > 0.0 {
        item.created_at
    } else {
        now_secs()
    };
    conn.execute(
        "INSERT INTO downloads(job_id, title, ok, file, ext, rating, size, author, cover, \
         error, created_at) \
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            item.job_id,
            item.title,
            if item.ok { 1 } else { 0 },
            item.file,
            item.ext,
            item.rating,
            item.size,
            item.author,
            item.cover,
            item.error,
            created_at
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 最近下载记录（按 id 倒序），`limit` 限制在 1~200，传 0 或负数默认 50。
pub fn list_downloads(conn: &Connection, limit: i64) -> StoreResult<Vec<DownloadRecord>> {
    let limit = if limit <= 0 { 50 } else { limit.min(200) };
    let mut stmt = conn.prepare(
        "SELECT id, job_id, title, ok, file, ext, rating, size, author, cover, error, \
         created_at FROM downloads ORDER BY id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit], |row| {
        Ok(DownloadRecord {
            id: row.get(0)?,
            job_id: row.get(1)?,
            title: row.get(2)?,
            ok: row.get::<_, i64>(3)? != 0,
            file: row.get(4)?,
            ext: row.get(5)?,
            rating: row.get(6)?,
            size: row.get(7)?,
            author: row.get(8)?,
            cover: row.get(9)?,
            error: row.get(10)?,
            created_at: row.get(11)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_home;

    #[test]
    fn provider_crud_key_handling_and_mask() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        assert!(list_providers(&conn).unwrap().is_empty());

        // 新建（带密钥）
        let id = save_provider(
            &conn,
            &LlmProviderInput {
                name: "DeepSeek".into(),
                base_url: " https://api.deepseek.com/ ".into(),
                model: "deepseek-chat".into(),
                api_key: "sk-1234567890abcdef".into(),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(id > 0);

        let list = list_providers(&conn).unwrap();
        assert_eq!(list.len(), 1);
        let p = &list[0];
        assert_eq!(p.name, "DeepSeek");
        assert_eq!(p.kind, "openai");
        assert_eq!(p.base_url, "https://api.deepseek.com", "应去掉尾部斜杠");
        assert!(p.enabled);
        assert!(p.has_key);
        assert_eq!(p.key_mask, "sk-****cdef");
        assert_eq!(
            get_provider_key(&conn, id).unwrap().as_deref(),
            Some("sk-1234567890abcdef")
        );

        // 明文不能出现在序列化结果里
        let text = serde_json::to_string(&list).unwrap();
        assert!(!text.contains("sk-1234567890abcdef"));

        // 更新：api_key 空串保留原密钥
        save_provider(
            &conn,
            &LlmProviderInput {
                id: Some(id),
                name: "DeepSeek v2".into(),
                base_url: "https://api.deepseek.com".into(),
                model: "deepseek-reasoner".into(),
                api_key: String::new(),
                enabled: false,
                kind: "openai".into(),
            },
        )
        .unwrap();
        let p = get_provider(&conn, id).unwrap().unwrap();
        assert_eq!(p.name, "DeepSeek v2");
        assert_eq!(p.model, "deepseek-reasoner");
        assert!(!p.enabled);
        assert_eq!(p.key_mask, "sk-****cdef");
        assert_eq!(
            get_provider_key(&conn, id).unwrap().as_deref(),
            Some("sk-1234567890abcdef")
        );

        // 更新：提供新密钥则替换
        save_provider(
            &conn,
            &LlmProviderInput {
                id: Some(id),
                name: "DeepSeek v2".into(),
                base_url: "https://api.deepseek.com".into(),
                model: "deepseek-reasoner".into(),
                api_key: "new-key-abcdefghijkl".into(),
                enabled: true,
                kind: "openai".into(),
            },
        )
        .unwrap();
        assert_eq!(
            get_provider_key(&conn, id).unwrap().as_deref(),
            Some("new-key-abcdefghijkl")
        );
        assert_eq!(get_provider(&conn, id).unwrap().unwrap().key_mask, "new****ijkl");

        // 单独切换 enabled
        toggle_provider(&conn, id, false).unwrap();
        assert!(!get_provider(&conn, id).unwrap().unwrap().enabled);
        toggle_provider(&conn, id, true).unwrap();
        assert!(get_provider(&conn, id).unwrap().unwrap().enabled);
        assert!(toggle_provider(&conn, 999, true).is_err());

        // 更新不存在的 id 报错
        let err = save_provider(
            &conn,
            &LlmProviderInput {
                id: Some(999),
                name: "x".into(),
                base_url: "https://x".into(),
                model: "m".into(),
                ..Default::default()
            },
        );
        assert!(err.is_err());

        // 删除
        assert!(delete_provider(&conn, id).unwrap());
        assert!(!delete_provider(&conn, id).unwrap());
        assert!(list_providers(&conn).unwrap().is_empty());
        assert_eq!(get_provider_key(&conn, id).unwrap(), None);
    }

    #[test]
    fn provider_without_key_and_validation() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        let id = save_provider(
            &conn,
            &LlmProviderInput {
                name: "Local".into(),
                base_url: "http://localhost:11434/v1".into(),
                model: "qwen".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let p = get_provider(&conn, id).unwrap().unwrap();
        assert!(!p.has_key);
        assert_eq!(p.key_mask, "");
        assert_eq!(get_provider_key(&conn, id).unwrap(), None);

        // 必填校验
        assert!(save_provider(&conn, &LlmProviderInput::default()).is_err());
    }

    #[test]
    fn mail_account_crud_keeps_password() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();

        // 新建空密码被拒
        let err = save_mail_account(
            &conn,
            &MailAccountInput {
                name: "主邮箱".into(),
                email: "a@example.com".into(),
                smtp_host: "smtp.example.com".into(),
                imap_host: "imap.example.com".into(),
                ..Default::default()
            },
        );
        assert!(err.is_err());

        let id = save_mail_account(
            &conn,
            &MailAccountInput {
                name: "主邮箱".into(),
                email: "a@example.com".into(),
                smtp_host: "smtp.example.com".into(),
                smtp_port: 465,
                imap_host: "imap.example.com".into(),
                imap_port: 993,
                password: "mail-password-超长".into(),
                use_ssl: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(id > 0);

        let list = list_mail_accounts(&conn).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].email, "a@example.com");
        assert!(list[0].has_password);
        assert!(list[0].use_ssl);
        let text = serde_json::to_string(&list).unwrap();
        assert!(!text.contains("mail-password-超长"));
        assert!(!text.contains("password_enc"));
        assert_eq!(
            get_mail_password(&conn, id).unwrap().as_deref(),
            Some("mail-password-超长")
        );

        // 按邮箱（大小写不敏感）更新，空密码保留原密码
        let same_id = save_mail_account(
            &conn,
            &MailAccountInput {
                name: "主邮箱改名".into(),
                email: "A@Example.com".into(),
                smtp_host: "smtp2.example.com".into(),
                smtp_port: 587,
                imap_host: "imap2.example.com".into(),
                imap_port: 143,
                password: String::new(),
                use_ssl: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(same_id, id);
        let acc = get_mail_account(&conn, id).unwrap().unwrap();
        assert_eq!(acc.name, "主邮箱改名");
        assert_eq!(acc.smtp_host, "smtp2.example.com");
        assert_eq!(acc.smtp_port, 587);
        assert!(!acc.use_ssl);
        assert!(acc.has_password);
        assert_eq!(
            get_mail_password(&conn, id).unwrap().as_deref(),
            Some("mail-password-超长")
        );

        // 按 id 更新并换密码
        save_mail_account(
            &conn,
            &MailAccountInput {
                id: Some(id),
                name: "主邮箱改名".into(),
                email: "a@example.com".into(),
                smtp_host: "smtp2.example.com".into(),
                smtp_port: 587,
                imap_host: "imap2.example.com".into(),
                imap_port: 143,
                password: "new-mail-password".into(),
                use_ssl: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            get_mail_password(&conn, id).unwrap().as_deref(),
            Some("new-mail-password")
        );
        // 更新不存在的 id 报错
        assert!(save_mail_account(
            &conn,
            &MailAccountInput {
                id: Some(999),
                name: "x".into(),
                email: "x@example.com".into(),
                smtp_host: "s".into(),
                imap_host: "i".into(),
                password: "p".into(),
                ..Default::default()
            }
        )
        .is_err());

        assert!(delete_mail_account(&conn, id).unwrap());
        assert!(!delete_mail_account(&conn, id).unwrap());
        assert!(list_mail_accounts(&conn).unwrap().is_empty());
    }

    #[test]
    fn downloads_insert_and_list() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        let id1 = insert_download(
            &conn,
            &NewDownload {
                job_id: "job1".into(),
                title: "三体".into(),
                ok: true,
                file: "/tmp/三体.epub".into(),
                ext: "epub".into(),
                rating: 4.8,
                size: 1024,
                ..Default::default()
            },
        )
        .unwrap();
        let id2 = insert_download(
            &conn,
            &NewDownload {
                job_id: "job1".into(),
                title: "剑来".into(),
                ok: false,
                error: "额度不足".into(),
                created_at: 123.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(id2 > id1);
        let rows = list_downloads(&conn, 10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].title, "剑来", "按 id 倒序");
        assert!(!rows[0].ok);
        assert_eq!(rows[0].created_at, 123.0);
        assert_eq!(rows[1].title, "三体");
        assert!(rows[1].ok);
        assert!(rows[1].created_at > 0.0);
        assert_eq!(list_downloads(&conn, 1).unwrap().len(), 1);
    }

    #[test]
    fn downloads_carry_author_and_cover() {
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        let id = insert_download(
            &conn,
            &NewDownload {
                job_id: "job-cover".into(),
                title: "斗破苍穹".into(),
                ok: true,
                author: "天蚕土豆".into(),
                cover: "https://img.example/a.jpg".into(),
                file: "/tmp/斗破苍穹.epub".into(),
                ext: "epub".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let rows = list_downloads(&conn, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].author, "天蚕土豆", "作者应写入并读回");
        assert_eq!(
            rows[0].cover,
            "https://img.example/a.jpg",
            "封皮应写入并读回"
        );
        // 没传作者 / 封皮时按空串读回，不报错。
        insert_download(
            &conn,
            &NewDownload {
                job_id: "job-plain".into(),
                title: "无名书".into(),
                ok: false,
                error: "额度用完".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let rows = list_downloads(&conn, 10).unwrap();
        let plain = rows
            .iter()
            .find(|row| row.title == "无名书")
            .expect("应能查到");
        assert_eq!(plain.author, "", "未传作者应为空串");
        assert_eq!(plain.cover, "", "未传封皮应为空串");
    }

    #[test]
    fn downloads_author_cover_columns_are_backfilled_on_old_db() {
        // 用「旧库」建表：只跑 v3 原始 SCHEMA（不含 author / cover 列），再走一遍迁移。
        let _home = temp_home();
        let conn = crate::in_memory().unwrap();
        conn.execute_batch(dailybooks_core::schema::SCHEMA).unwrap();
        dailybooks_core::schema::migrate(&conn).unwrap();
        dailybooks_core::schema::init(&conn).unwrap();
        for column in ["author", "cover"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('downloads') WHERE name = ?1",
                    [column],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "downloads 应补上新列 {column}");
        }
    }
}
