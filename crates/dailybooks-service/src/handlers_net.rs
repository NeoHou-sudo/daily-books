//! Z-Library / 下载 / 大模型 / 邮箱 handlers。

use crate::{
    err, get_i64_or, get_opt_bool, get_opt_i64, get_opt_raw_str, get_opt_str, require_str,
    AppService,
};
use dailybooks_core::config::{self, SECRET_ZLIB_EMAIL, SECRET_ZLIB_PASSWORD};
use dailybooks_net::{door, llm, mail, zlib};
use dailybooks_store as store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) fn handle(svc: &AppService, method: &str, params: &Value) -> Option<Value> {
    let result = match method {
        "zlib.status" => zlib_status(svc),
        "zlib.login" => zlib_login(svc, params),
        "zlib.logout" => zlib_logout(svc),
        "zlib.quota" => zlib_quota(svc),
        "zlib.address.refresh" => zlib_address_refresh(svc, params),
        "zlib.search" => zlib_search(svc, params),
        "download.run" => download_run(svc, params),
        "download.history" => download_history(svc, params),
        "llm.providers" => llm_providers(svc),
        "llm.provider.save" => llm_provider_save(svc, params),
        "llm.provider.delete" => llm_provider_delete(svc, params),
        "llm.provider.toggle" => llm_provider_toggle(svc, params),
        "llm.provider.test" => llm_provider_test(svc, params),
        "mail.accounts" => mail_accounts(svc),
        "mail.account.save" => mail_account_save(svc, params),
        "mail.account.delete" => mail_account_delete(svc, params),
        "mail.test" => mail_test(svc, params),
        "mail.magic" => mail_magic(svc, params),
        _ => return None,
    };
    Some(match result {
        Ok(value) => value,
        Err(message) => err(message),
    })
}

// ------------------------------------------------------------------ Z-Library 通用辅助

fn load_zlib_creds(
    svc: &AppService,
    conn: &Connection,
) -> Result<(String, Option<String>, bool), String> {
    let key = svc.secret_key_path();
    let email = store::get_secret_with_key(conn, &key, SECRET_ZLIB_EMAIL)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let password = store::get_secret_with_key(conn, &key, SECRET_ZLIB_PASSWORD)
        .map_err(|e| e.to_string())?;
    let configured = !email.trim().is_empty()
        && password.as_deref().map(|p| !p.is_empty()).unwrap_or(false);
    Ok((email.trim().to_string(), password, configured))
}

fn cached_address(conn: &Connection) -> Result<Option<(String, String)>, String> {
    let Some(state) = store::get_state(conn, "last_good").map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let Some(obj) = state.as_object() else {
        return Ok(None);
    };
    let Some(addr) = obj
        .get("address")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(None);
    };
    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("seed");
    Ok(Some((
        addr.trim_end_matches('/').to_string(),
        source.to_string(),
    )))
}

/// `last_good` 是否还在缓存期（6 小时）内。
fn last_good_is_fresh(conn: &Connection) -> Result<bool, String> {
    let Some(state) = store::get_state(conn, "last_good").map_err(|e| e.to_string())? else {
        return Ok(false);
    };
    let checked_ts = state
        .get("checked_ts")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    Ok(store::now_secs() - checked_ts < door::CACHE_TTL as f64)
}

fn resolve_address(conn: &Connection) -> Result<(String, String), String> {
    if let Some(found) = cached_address(conn)? {
        return Ok(found);
    }
    let settings = store::load_settings(conn).map_err(|e| e.to_string())?;
    let base = settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .trim_end_matches('/')
        .to_string();
    if !base.is_empty() {
        return Ok((base, "config".to_string()));
    }
    Ok((zlib::DEFAULT_BASE.to_string(), "seed".to_string()))
}

/// 取上次保存的官方域名清单（`last_good.domains`）；没有时为空。
fn last_good_domains(conn: &Connection) -> Vec<String> {
    store::get_state(conn, "last_good")
        .ok()
        .flatten()
        .and_then(|v| v.get("domains").and_then(Value::as_array).cloned())
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn record_last_good(
    conn: &Connection,
    address: &str,
    source: &str,
    candidates: &[String],
    domains: &[String],
) -> Result<(), String> {
    let state = json!({
        "address": address,
        "source": source,
        "candidates": candidates,
        "domains": domains,
        "checked_at": door::now_iso(),
        "checked_ts": store::now_secs(),
    });
    store::set_state(conn, "last_good", &state).map_err(|e| e.to_string())
}

fn quota_json(q: &zlib::Quota) -> Value {
    json!({
        "used": q.used,
        "limit": q.limit,
        "remaining": q.remaining,
        "reset_text": q.reset_text,
        "checked_at": q.checked_at,
    })
}

fn store_quota(svc: &AppService, conn: &Connection, q: &zlib::Quota) {
    if let Ok(mut guard) = svc.zlib_quota.lock() {
        *guard = Some(q.clone());
    }
    let _ = store::set_state(conn, "zlib_quota", &quota_json(q));
}

fn cached_quota(svc: &AppService, conn: &Connection) -> Option<zlib::Quota> {
    if let Ok(guard) = svc.zlib_quota.lock() {
        if let Some(q) = guard.as_ref() {
            return Some(q.clone());
        }
    }
    let state = store::get_state(conn, "zlib_quota").ok().flatten()?;
    serde_json::from_value::<zlib::Quota>(state).ok().filter(|q| {
        q.limit > 0 || q.used > 0 || !q.checked_at.trim().is_empty()
    })
}

fn set_session(svc: &AppService, client: Option<Arc<zlib::ZlibClient>>) {
    if let Ok(mut guard) = svc.zlib.lock() {
        *guard = client;
    }
}

fn apply_format_priority(client: &zlib::ZlibClient, settings: &Value) {
    let collect = |key: &str| -> Vec<String> {
        settings
            .get(key)
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    };
    let order = collect("format_priority");
    let disabled = collect("format_disabled");
    client.set_format_priority(&order, &disabled);
}

fn get_client(
    svc: &AppService,
    conn: &Connection,
    settings: &Value,
    require_credentials: bool,
) -> Result<Arc<zlib::ZlibClient>, String> {
    if let Ok(guard) = svc.zlib.lock() {
        if let Some(client) = guard.as_ref() {
            apply_format_priority(client, settings);
            return Ok(client.clone());
        }
    }
    let (email, password, configured) = load_zlib_creds(svc, conn)?;
    if require_credentials && !configured {
        return Err("请先登录 Z-Library 账号".to_string());
    }
    let (address, _source) = resolve_address(conn)?;
    let client = Arc::new(zlib::ZlibClient::new(
        address,
        email,
        password.unwrap_or_default(),
    ));
    apply_format_priority(&client, settings);
    if let Ok(mut guard) = svc.zlib.lock() {
        *guard = Some(client.clone());
    }
    Ok(client)
}

fn push_unique(list: &mut Vec<String>, value: String) {
    let trimmed = value.trim().to_string();
    if !trimmed.is_empty() && !list.contains(&trimmed) {
        list.push(trimmed);
    }
}

// ------------------------------------------------------------------ Z-Library handlers

fn zlib_status(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let (email, _password, configured) = load_zlib_creds(svc, &conn)?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let (address, source) = match cached_address(&conn)? {
        Some(found) => found,
        None => {
            let base = settings
                .get("zlib_base")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .trim_end_matches('/')
                .to_string();
            if !base.is_empty() {
                (base, "config".to_string())
            } else {
                (zlib::DEFAULT_BASE.to_string(), "seed".to_string())
            }
        }
    };
    let quota = if configured {
        cached_quota(svc, &conn)
            .map(|q| quota_json(&q))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    Ok(json!({
        "ok": true,
        "configured": configured,
        "email": if configured { email } else { String::new() },
        "address": address,
        "address_source": source,
        "quota": quota,
    }))
}

/// 登录失败是不是「入口被人机验证拦截」（403/503）。
fn is_entry_blocked(err: &zlib::NetError) -> bool {
    match err {
        zlib::NetError::Blocked(_) => true,
        zlib::NetError::HttpStatus { status, .. } => *status == 403 || *status == 503,
        _ => false,
    }
}

fn zlib_login(svc: &AppService, params: &Value) -> Result<Value, String> {
    let email = require_str(params, "email", "请输入正确的邮箱地址")?;
    if !email.contains('@') {
        return Err("请输入正确的邮箱地址".to_string());
    }
    let password = get_opt_raw_str(params, "password")?.unwrap_or_default();
    if password.is_empty() {
        return Err("请输入密码".to_string());
    }
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let (address, source) = resolve_address(&conn)?;
    let mut client =
        Arc::new(zlib::ZlibClient::new(address.clone(), email.clone(), password.clone()));
    apply_format_priority(&client, &settings);
    let mut tried: Vec<String> = vec![address.clone()];
    let mut used_address = address.clone();
    let mut switched = false;
    let result = match client.login() {
        Ok(result) => result,
        Err(first_err) if is_entry_blocked(&first_err) => {
            // 入口被人机验证拦截（403/503）：换上一个可用入口列表里的其它域名再试一次。
            let mut retry_result = None;
            if let Some(last) = store::get_state(&conn, "last_good").map_err(|e| e.to_string())? {
                let domains: Vec<String> = last
                    .get("domains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                for domain in domains {
                    let normalised = door::normalise_base(&domain);
                    let candidate = if normalised.is_empty() {
                        let host = door::clean_host(&domain);
                        if host.is_empty() {
                            continue;
                        }
                        format!("https://{host}")
                    } else {
                        normalised
                    };
                    if tried.iter().any(|item| item == &candidate) {
                        continue;
                    }
                    tried.push(candidate.clone());
                    let retry_client =
                        Arc::new(zlib::ZlibClient::new(candidate.clone(), email.clone(), password.clone()));
                    apply_format_priority(&retry_client, &settings);
                    match retry_client.login() {
                        Ok(result) => {
                            client = retry_client;
                            used_address = candidate.clone();
                            switched = true;
                            retry_result = Some(Ok(result));
                            break;
                        }
                        Err(err) => {
                            retry_result = Some(Err(err));
                        }
                    }
                }
            }
            match retry_result {
                Some(Ok(result)) => result,
                Some(Err(err)) => return Err(err.to_string()),
                None => return Err(first_err.to_string()),
            }
        }
        Err(err) => return Err(err.to_string()),
    };

    let key = svc.secret_key_path();
    store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, &email)
        .map_err(|e| e.to_string())?;
    store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, &password)
        .map_err(|e| e.to_string())?;

    if !result.address.trim().is_empty() {
        used_address = result.address.trim().trim_end_matches('/').to_string();
    }
    let candidates = tried.clone();
    let domains = last_good_domains(&conn);
    record_last_good(&conn, &used_address, &source, &candidates, &domains)?;
    store_quota(svc, &conn, &result.quota);
    set_session(svc, Some(client));

    Ok(json!({
        "ok": true,
        "email": result.email,
        "address": used_address,
        "quota": quota_json(&result.quota),
        "switched": switched,
    }))
}

fn zlib_logout(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    store::delete_secret(&conn, SECRET_ZLIB_EMAIL).map_err(|e| e.to_string())?;
    store::delete_secret(&conn, SECRET_ZLIB_PASSWORD).map_err(|e| e.to_string())?;
    set_session(svc, None);
    if let Ok(mut guard) = svc.zlib_quota.lock() {
        *guard = None;
    }
    let _ = store::set_state(&conn, "zlib_quota", &Value::Null);
    Ok(json!({"ok": true}))
}

fn zlib_quota(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let (_email, _password, configured) = load_zlib_creds(svc, &conn)?;
    if !configured {
        return Err("还没保存 Z-Library 账号，请先登录".to_string());
    }
    let client = get_client(svc, &conn, &settings, true)?;
    let quota = client.quota().map_err(|e| e.to_string())?;
    store_quota(svc, &conn, &quota);
    let mut value = quota_json(&quota);
    if let Some(obj) = value.as_object_mut() {
        obj.insert("ok".to_string(), Value::Bool(true));
    }
    Ok(value)
}

fn zlib_address_refresh(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let method = get_opt_str(params, "method")?
        .unwrap_or_else(|| "auto".to_string())
        .to_ascii_lowercase();
    let method = if method.is_empty() {
        "auto".to_string()
    } else {
        method
    };
    if !["auto", "eapi", "mirror", "mail"].contains(&method.as_str()) {
        return Err("method 仅支持 auto / eapi / mirror / mail".to_string());
    }
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // 6 小时内探测过的地址：先用 3 秒快速确认一次还活着，活着就直接返回，不重新全量探测。
    if !force && method == "auto" && last_good_is_fresh(&conn)? {
        if let Some((addr, source)) = cached_address(&conn)? {
            if door::probe_reachable(&addr, 3.0).ok {
                return Ok(json!({
                    "ok": true,
                    "address": addr,
                    "source": source,
                    "candidates": [addr],
                    "cached": true,
                }));
            }
        }
    }
    let timeout = door::PROBE_TIMEOUT;
    let mut candidates: Vec<String> = Vec::new();
    let mut preferred: Vec<String> = Vec::new();

    let last = store::get_state(&conn, "last_good").map_err(|e| e.to_string())?;
    let last_domains: Vec<String> = last
        .as_ref()
        .and_then(|v| v.get("domains"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if let Some(last_obj) = last.as_ref().and_then(Value::as_object) {
        if let Some(addr) = last_obj
            .get("address")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            push_unique(&mut preferred, addr.to_string());
        }
    }
    for domain in &last_domains {
        push_unique(&mut preferred, domain.clone());
    }

    // 1. Magic Email 回信里的个人入口
    let mail_entry = store::get_state(&conn, "mail_address")
        .map_err(|e| e.to_string())?
        .and_then(|v| {
            v.get("address")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty());
    if let Some(addr) = mail_entry {
        if method == "mail" {
            push_unique(&mut candidates, addr.clone());
            record_last_good(&conn, &addr, "mail", &candidates, &last_domains)?;
            set_session(svc, None);
            return Ok(json!({
                "ok": true, "address": addr, "source": "mail", "candidates": candidates,
            }));
        }
        if method == "auto" {
            push_unique(&mut candidates, addr.clone());
            if door::probe_reachable(&addr, timeout).ok {
                record_last_good(&conn, &addr, "mail", &candidates, &last_domains)?;
                set_session(svc, None);
                return Ok(json!({
                    "ok": true, "address": addr, "source": "mail", "candidates": candidates,
                }));
            }
        }
    }
    if method == "mail" {
        return Err("还没有收到 Magic Email 的个人入口，请先发信或改用自动探测".to_string());
    }

    // 2. 设置里显式填写的入口
    let base_raw = settings
        .get("zlib_base")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if !base_raw.is_empty() {
        let normalised = door::normalise_base(&base_raw);
        let base_norm = if normalised.is_empty() {
            base_raw.trim_end_matches('/').to_string()
        } else {
            normalised
        };
        push_unique(&mut preferred, base_raw.clone());
        if method == "auto" || method == "eapi" {
            push_unique(&mut candidates, base_norm.clone());
            let host = door::clean_host(&base_raw);
            if !host.is_empty() {
                let probed = door::probe_eapi(&host, timeout);
                if probed.ok {
                    let addr = if base_norm.is_empty() {
                        format!("https://{host}")
                    } else {
                        base_norm
                    };
                    record_last_good(&conn, &addr, "config", &candidates, &probed.domains)?;
                    set_session(svc, None);
                    return Ok(json!({
                        "ok": true, "address": addr, "source": "config", "candidates": candidates,
                    }));
                }
            }
        }
    }

    // 3. eapi / 镜像探测
    let result = door::discover_with_hosts(&method, timeout, &preferred);
    for candidate in &result.candidates {
        push_unique(&mut candidates, candidate.clone());
    }
    if result.ok && !result.address.trim().is_empty() {
        let address = result.address.trim().trim_end_matches('/').to_string();
        let source = if result.source.trim().is_empty() {
            "mirror".to_string()
        } else {
            result.source.clone()
        };
        record_last_good(&conn, &address, &source, &candidates, &result.domains)?;
        set_session(svc, None);
        return Ok(json!({
            "ok": true, "address": address, "source": source, "candidates": candidates,
        }));
    }
    let message = if result.error.trim().is_empty() {
        "所有候选入口都没有响应，请稍后再试".to_string()
    } else {
        result.error
    };
    Err(message)
}

fn zlib_search(svc: &AppService, params: &Value) -> Result<Value, String> {
    let keyword = require_str(params, "keyword", "请输入搜索关键词")?;
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let client = get_client(svc, &conn, &settings, true)?;
    match client.search(&keyword) {
        Ok(cards) => Ok(json!({"ok": true, "cards": cards})),
        Err(first_err) if is_entry_blocked(&first_err) => {
            // 入口被人机验证拦截（403/503）：换 last_good 里其它域名再试一次，
            // 成功后记住新入口并替换缓存的客户端。
            let (email, password, _) = load_zlib_creds(svc, &conn)?;
            let mut tried: Vec<String> =
                vec![client.base_url().trim_end_matches('/').to_string()];
            let mut last_err = first_err.to_string();
            if let Some(last) = store::get_state(&conn, "last_good").map_err(|e| e.to_string())? {
                let domains: Vec<String> = last
                    .get("domains")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                for domain in domains {
                    let normalised = door::normalise_base(&domain);
                    let candidate = if normalised.is_empty() {
                        let host = door::clean_host(&domain);
                        if host.is_empty() {
                            continue;
                        }
                        format!("https://{host}")
                    } else {
                        normalised
                    };
                    let candidate = candidate.trim_end_matches('/').to_string();
                    if tried.iter().any(|item| item == &candidate) {
                        continue;
                    }
                    tried.push(candidate.clone());
                    let retry_client = Arc::new(zlib::ZlibClient::new(
                        candidate.clone(),
                        email.clone(),
                        password.clone().unwrap_or_default(),
                    ));
                    apply_format_priority(&retry_client, &settings);
                    match retry_client.search(&keyword) {
                        Ok(cards) => {
                            let domains = last_good_domains(&conn);
                            record_last_good(&conn, &candidate, "mirror", &tried, &domains)?;
                            set_session(svc, Some(retry_client));
                            return Ok(json!({"ok": true, "cards": cards, "switched": true}));
                        }
                        Err(err) => last_err = err.to_string(),
                    }
                }
            }
            Err(last_err)
        }
        Err(err) => Err(err.to_string()),
    }
}

// ------------------------------------------------------------------ 下载

fn expand_tilde(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return config::home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return config::home_dir().join(rest);
    }
    PathBuf::from(raw)
}

fn default_downloads_dir() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_DOWNLOAD_DIR") {
        if !xdg.trim().is_empty() {
            return expand_tilde(&xdg);
        }
    }
    config::home_dir().join("Downloads")
}

fn download_dir(svc: &AppService, settings: &Value) -> PathBuf {
    let chosen = settings
        .get("download_dir")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let raw = if !chosen.is_empty() {
        expand_tilde(&chosen)
    } else if let Ok(env_dir) = std::env::var("DAILY_BOOKS_DOWNLOADS") {
        if env_dir.trim().is_empty() {
            default_downloads_dir()
        } else {
            expand_tilde(env_dir.trim())
        }
    } else {
        default_downloads_dir()
    };
    config::ensure_dir_or_fallback(&raw, &svc.data_home.join("downloads"))
}

fn download_run(svc: &AppService, params: &Value) -> Result<Value, String> {
    let titles_val = params
        .get("titles")
        .ok_or_else(|| "请提供要下载的书名列表".to_string())?;
    let arr = titles_val
        .as_array()
        .ok_or_else(|| "参数 titles 必须是字符串数组".to_string())?;
    let mut titles: Vec<String> = Vec::new();
    for (idx, value) in arr.iter().enumerate() {
        let text = value
            .as_str()
            .ok_or_else(|| format!("参数 titles 的第 {} 项必须是字符串", idx + 1))?;
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            titles.push(trimmed.to_string());
        }
    }
    if titles.is_empty() {
        return Err("请提供要下载的书名列表".to_string());
    }
    if titles.len() > 10 {
        return Err("一次最多下载 10 本".to_string());
    }
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let client = get_client(svc, &conn, &settings, true)?;
    let dest_dir = download_dir(svc, &settings);
    let prefer: Option<String> = settings
        .get("format_priority")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(Value::as_str)
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let results = client.download(&titles, &dest_dir, prefer.as_deref());
    let job_id = uuid::Uuid::new_v4().simple().to_string();
    let mut out_results = Vec::with_capacity(results.len());
    let mut ok_count = 0i64;
    for item in &results {
        if item.ok {
            ok_count += 1;
        }
        out_results.push(json!({
            "ok": item.ok,
            "title": item.title,
            "file": item.file,
            "ext": item.ext,
            "rating": item.rating,
            "size": item.size,
            "error": item.error,
            "seconds": item.seconds,
        }));
        let _ = store::insert_download(
            &conn,
            &store::NewDownload {
                job_id: job_id.clone(),
                title: item.title.clone(),
                ok: item.ok,
                file: item.file.clone(),
                ext: item.ext.clone(),
                rating: item.rating,
                size: item.size as i64,
                error: item.error.clone(),
                created_at: 0.0,
            },
        );
    }
    Ok(json!({"ok": true, "results": out_results, "ok_count": ok_count}))
}

fn download_history(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let limit = get_i64_or(params, "limit", 50)?;
    let items = store::list_downloads(&conn, limit).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "items": items}))
}

// ------------------------------------------------------------------ 大模型

fn sync_llm_settings(conn: &Connection) -> Result<(), String> {
    let providers = store::list_providers(conn).map_err(|e| e.to_string())?;
    let enabled: Vec<&store::LlmProvider> = providers.iter().filter(|p| p.enabled).collect();
    let current = store::load_settings(conn).map_err(|e| e.to_string())?;
    let current_id = current
        .get("llm_provider_id")
        .map(|v| match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let new_id = if enabled.is_empty() {
        String::new()
    } else if enabled.iter().any(|p| p.id.to_string() == current_id) {
        current_id
    } else {
        enabled[0].id.to_string()
    };
    store::save_settings(
        conn,
        &json!({
            "llm_enabled": !enabled.is_empty(),
            "llm_provider_id": new_id,
        }),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

fn llm_providers(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let providers = store::list_providers(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "providers": providers}))
}

fn llm_provider_save(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id_opt = get_opt_i64(params, "id")?;
    let existing = match id_opt {
        Some(id) => Some(
            store::get_provider(&conn, id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("没有这个大模型配置（id={id}）"))?,
        ),
        None => None,
    };
    let name = require_str(params, "name", "请填写服务商名称")?;
    let kind_raw = get_opt_str(params, "kind")?.unwrap_or_default();
    let kind = if kind_raw.is_empty() {
        "openai".to_string()
    } else {
        kind_raw.to_ascii_lowercase()
    };
    if kind != "openai" && kind != "anthropic" {
        return Err("kind 仅支持 openai 或 anthropic".to_string());
    }
    let base_url = require_str(params, "base_url", "请填写接口地址 base_url")?;
    if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
        return Err("接口地址需以 http:// 或 https:// 开头".to_string());
    }
    let model = require_str(params, "model", "请填写模型名称 model")?;
    let enabled = match get_opt_bool(params, "enabled")? {
        Some(value) => value,
        None => existing.as_ref().map(|p| p.enabled).unwrap_or(true),
    };
    let api_key = get_opt_raw_str(params, "api_key")?.unwrap_or_default();
    let input = store::LlmProviderInput {
        id: id_opt,
        name,
        kind,
        base_url,
        model,
        api_key,
        enabled,
    };
    let id = store::save_provider(&conn, &input).map_err(|e| e.to_string())?;
    sync_llm_settings(&conn)?;
    Ok(json!({"ok": true, "id": id}))
}

fn llm_provider_delete(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少服务商 id".to_string())?;
    let deleted = store::delete_provider(&conn, id).map_err(|e| e.to_string())?;
    if !deleted {
        return Err(format!("没有这个大模型配置（id={id}）"));
    }
    sync_llm_settings(&conn)?;
    Ok(json!({"ok": true}))
}

fn llm_provider_toggle(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少服务商 id".to_string())?;
    let enabled = get_opt_bool(params, "enabled")?.ok_or_else(|| "缺少参数 enabled".to_string())?;
    store::toggle_provider(&conn, id, enabled).map_err(|e| e.to_string())?;
    sync_llm_settings(&conn)?;
    Ok(json!({"ok": true, "id": id, "enabled": enabled}))
}

fn llm_provider_test(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少服务商 id".to_string())?;
    let provider = store::get_provider(&conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("没有这个大模型配置（id={id}）"))?;
    let api_key = store::get_provider_key(&conn, id)
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    if api_key.trim().is_empty() {
        return Err(format!("「{}」没有配置 API Key", provider.name));
    }
    let net_provider = llm::LlmProvider {
        id: provider.id,
        name: provider.name,
        kind: provider.kind,
        base_url: provider.base_url,
        model: provider.model,
        api_key,
        enabled: provider.enabled,
    };
    let result = llm::test_provider(&net_provider, llm::DEFAULT_TIMEOUT)?;
    Ok(json!({
        "ok": true,
        "model": result.model,
        "reply": result.reply,
        "elapsed": result.elapsed,
    }))
}

// ------------------------------------------------------------------ 邮箱

fn mail_accounts(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let accounts = store::list_mail_accounts(&conn).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "accounts": accounts}))
}

fn mail_account_save(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id_opt = get_opt_i64(params, "id")?;
    let existing = match id_opt {
        Some(id) => Some(
            store::get_mail_account(&conn, id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("没有这个邮箱账号（id={id}）"))?,
        ),
        None => None,
    };
    let name = require_str(params, "name", "邮箱账号名称不能为空")?;
    let email = require_str(params, "email", "邮箱地址不能为空")?;
    let smtp_host = require_str(params, "smtp_host", "SMTP / IMAP 服务器不能为空")?;
    let imap_host = require_str(params, "imap_host", "SMTP / IMAP 服务器不能为空")?;
    let smtp_port = match get_opt_i64(params, "smtp_port")? {
        Some(port) => port,
        None => existing.as_ref().map(|a| a.smtp_port).unwrap_or(465),
    };
    let imap_port = match get_opt_i64(params, "imap_port")? {
        Some(port) => port,
        None => existing.as_ref().map(|a| a.imap_port).unwrap_or(993),
    };
    let use_ssl = match get_opt_bool(params, "use_ssl")? {
        Some(value) => value,
        None => existing.as_ref().map(|a| a.use_ssl).unwrap_or(true),
    };
    let password = get_opt_raw_str(params, "password")?.unwrap_or_default();
    let input = store::MailAccountInput {
        id: id_opt,
        name,
        email,
        smtp_host,
        smtp_port,
        imap_host,
        imap_port,
        password,
        use_ssl,
    };
    let id = store::save_mail_account(&conn, &input).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "id": id}))
}

fn mail_account_delete(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少邮箱账号 id".to_string())?;
    let deleted = store::delete_mail_account(&conn, id).map_err(|e| e.to_string())?;
    if !deleted {
        return Err(format!("没有这个邮箱账号（id={id}）"));
    }
    Ok(json!({"ok": true}))
}

fn net_mail_account(
    conn: &Connection,
    id: i64,
) -> Result<(store::MailAccount, Option<String>), String> {
    let account = store::get_mail_account(conn, id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("没有这个邮箱账号（id={id}）"))?;
    if !account.has_password {
        return Err("请先填写邮箱授权码或密码".to_string());
    }
    let password = store::get_mail_password(conn, id).map_err(|e| e.to_string())?;
    Ok((account, password))
}

fn to_net_mail(account: &store::MailAccount, password: String) -> mail::MailAccount {
    mail::MailAccount {
        email: account.email.clone(),
        smtp_host: account.smtp_host.clone(),
        smtp_port: account.smtp_port,
        imap_host: account.imap_host.clone(),
        imap_port: account.imap_port,
        password,
        use_ssl: account.use_ssl,
    }
}

fn mail_test(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少邮箱账号 id".to_string())?;
    let (account, password) = net_mail_account(&conn, id)?;
    let Some(password) = password else {
        return Err("请先填写邮箱授权码或密码".to_string());
    };
    let net_account = to_net_mail(&account, password);
    let result = mail::test_account(&net_account);
    Ok(json!({
        "ok": result.ok,
        "smtp": result.smtp,
        "imap": result.imap,
        "error": result.error,
    }))
}

fn mail_magic(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let id = get_opt_i64(params, "id")?.ok_or_else(|| "缺少邮箱账号 id".to_string())?;
    let wait_raw = get_i64_or(params, "wait_seconds", 180)?;
    let wait = if wait_raw <= 0 { 180 } else { wait_raw.min(600) } as u64;
    let (account, password) = net_mail_account(&conn, id)?;
    let Some(password) = password else {
        return Err("请先填写邮箱授权码或密码".to_string());
    };
    let net_account = to_net_mail(&account, password);
    let result = mail::send_magic_email(&net_account, wait);
    if !result.ok {
        let message = if result.message.trim().is_empty() {
            "发送 Magic Email 失败".to_string()
        } else {
            result.message
        };
        return Err(message);
    }
    let state = json!({
        "address": result.address,
        "email": account.email,
        "checked_at": door::now_iso(),
        "checked_ts": store::now_secs(),
    });
    store::set_state(&conn, "mail_address", &state).map_err(|e| e.to_string())?;
    Ok(json!({
        "ok": true,
        "address": result.address,
        "elapsed": result.elapsed,
        "message": result.message,
    }))
}
