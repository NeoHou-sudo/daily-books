//! Z-Library / 下载 / 大模型 / 邮箱 handlers。

use crate::{
    err, get_i64_or, get_opt_bool, get_opt_i64, get_opt_raw_str, get_opt_str, require_str,
    AppService,
};
use dailybooks_core::config::{self, SECRET_ZLIB_EMAIL, SECRET_ZLIB_PASSWORD};
use dailybooks_net::{book_detail, door, llm, mail, zlib};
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
        "zlib.sync" => zlib_sync_start(svc, params),
        "zlib.sync_status" => zlib_sync_status(svc),
        "zlib.search_history" => zlib_search_history(svc, params),
        // v3.10 AC2 / AC4：Z-Library 兜底简介 / 评论 / 在线试读链接。
        "books.zlib_info" => books_zlib_info(svc, params),
        "download.run" => download_run(svc, params),
        "download.status" => download_status(svc, params),
        "download.queue" => download_queue(svc, params),
        "download.cancel" => download_cancel(svc, params),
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
    let password =
        store::get_secret_with_key(conn, &key, SECRET_ZLIB_PASSWORD).map_err(|e| e.to_string())?;
    let configured =
        !email.trim().is_empty() && password.as_deref().map(|p| !p.is_empty()).unwrap_or(false);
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
    serde_json::from_value::<zlib::Quota>(state)
        .ok()
        .filter(|q| q.limit > 0 || q.used > 0 || !q.checked_at.trim().is_empty())
}

/// 内存里没额度时回退读持久化（冷启动 / 未登录），没有记录时返回 `null`。
fn persisted_quota_json(conn: &Connection) -> Value {
    store::get_state(conn, "zlib_quota")
        .ok()
        .flatten()
        .and_then(|value| serde_json::from_value::<zlib::Quota>(value).ok())
        .filter(|q| q.limit > 0 || q.used > 0 || !q.checked_at.trim().is_empty())
        .map(|q| quota_json(&q))
        .unwrap_or(Value::Null)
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
        // 未登录 / 内存里没额度时回退读持久化：重启后额度不该显示成空。
        persisted_quota_json(&conn)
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
    let mut client = Arc::new(zlib::ZlibClient::new(
        address.clone(),
        email.clone(),
        password.clone(),
    ));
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
                    let retry_client = Arc::new(zlib::ZlibClient::new(
                        candidate.clone(),
                        email.clone(),
                        password.clone(),
                    ));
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
    // 退出登录时清掉 Z-Library 派生数据；书架、阅读进度、已下载文件、下载记录都不动。
    let catalog_cleared =
        dailybooks_core::catalog::delete_catalog_by_origins(&conn, &["library", "downloads"])
            .unwrap_or(0);
    let _ = dailybooks_core::catalog::clear_snapshot(&conn);
    let search_cleared = store::clear_search_history(&conn).unwrap_or(0);
    crate::zlib_sync::clear_state(&conn);
    Ok(json!({
        "ok": true,
        "cleared": {"catalog": catalog_cleared, "search": search_cleared},
    }))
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
    let value = discover_zlib_address(&conn, &settings, &method, force)?;
    set_session(svc, None);
    Ok(value)
}

/// 探测并记住一个可用的 Z-Library 入口（`zlib.address.refresh` 与下载任务共用）。
pub(crate) fn discover_zlib_address(
    conn: &Connection,
    settings: &Value,
    method: &str,
    force: bool,
) -> Result<Value, String> {
    let method = method.trim().to_ascii_lowercase();
    let method = if method.is_empty() {
        "auto".to_string()
    } else {
        method
    };
    if !force && method == "auto" && last_good_is_fresh(conn)? {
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

    let last = store::get_state(conn, "last_good").map_err(|e| e.to_string())?;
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
    let mail_entry = store::get_state(conn, "mail_address")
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
            record_last_good(conn, &addr, "mail", &candidates, &last_domains)?;
                        return Ok(json!({
                "ok": true, "address": addr, "source": "mail", "candidates": candidates,
            }));
        }
        if method == "auto" {
            push_unique(&mut candidates, addr.clone());
            if door::probe_reachable(&addr, timeout).ok {
                record_last_good(conn, &addr, "mail", &candidates, &last_domains)?;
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
                    record_last_good(conn, &addr, "config", &candidates, &probed.domains)?;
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
        record_last_good(conn, &address, &source, &candidates, &result.domains)?;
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
        Ok(cards) => Ok(finish_search(&conn, &settings, &keyword, cards, false)),
        Err(first_err) if is_entry_blocked(&first_err) => {
            // 入口被人机验证拦截（403/503）：换 last_good 里其它域名再试一次，
            // 成功后记住新入口并替换缓存的客户端。
            let (email, password, _) = load_zlib_creds(svc, &conn)?;
            let mut tried: Vec<String> = vec![client.base_url().trim_end_matches('/').to_string()];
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
                            return Ok(finish_search(&conn, &settings, &keyword, cards, true));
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

/// 搜索成功后统一收尾：按开关过滤 CBZ，并按开关记录搜索词。
///
/// v3.4 AC10：成人词表过滤已移除，不再按书名过滤。
fn finish_search(
    conn: &Connection,
    settings: &Value,
    keyword: &str,
    cards: Vec<Value>,
    switched: bool,
) -> Value {
    let hide_cbz = settings
        .get("zlib_hide_cbz")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let total = cards.len();
    let kept: Vec<Value> = cards
        .into_iter()
        .filter(|card| {
            let ext = card.get("extension").and_then(Value::as_str).unwrap_or("");
            !(hide_cbz && dailybooks_core::taxonomy::is_cbz(ext))
        })
        .collect();
    let hidden = total.saturating_sub(kept.len());
    if settings
        .get("zlib_record_search")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        let _ = store::add_search_history(conn, keyword);
    }
    // v3.10 AC6：搜索结果和 `feed.column` 同口径补真封面与豆瓣评分，
    // 否则卡片只有 title/author/extension/rating，封面全靠前端设计封面兜底。
    let mut kept = kept;
    crate::card_enrich::enrich_cards(conn, &mut kept);
    let mut out = json!({"ok": true, "cards": kept, "hidden": hidden});
    if switched {
        out["switched"] = json!(true);
    }
    out
}

// ------------------------------------------------------------------ 书籍详情兜底

/// `books.zlib_info`：Z-Library 的书页简介 + 评论 + 在线试读链接（v3.10 AC2 / AC4）。
///
/// 豆瓣没有简介 / 短评的书用这条兜底。参数 `{title, author, book_id?}`：
/// - 已有 `book_id` 就直接抓书页；没有就按书名 + 作者搜一次（搜索结果卡片的
///   `<z-bookcard id=…>` 带 id）；
/// - 结果按「书名|作者」键缓存 30 天（`zlib_content`）；
/// - 试读链接**不缓存**：签名 7 天过期，每次调用现取。
fn books_zlib_info(svc: &AppService, params: &Value) -> Result<Value, String> {
    let title = require_str(params, "title", "请输入书名")?;
    let author = get_opt_str(params, "author")?.unwrap_or_default();
    let book_id_in = get_opt_str(params, "book_id")?.unwrap_or_default();
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let client = get_client(svc, &conn, &settings, true)?;

    // 缓存命中（30 天内）就不联网；试读链接永远现取。
    if let Some(cached) = store::get_zlib_content_for(&conn, &title, &author)
        .map_err(|e| e.to_string())?
    {
        if cached.is_fresh() {
            let mut reader_url = String::new();
            if !cached.book_id.is_empty() {
                reader_url = fetch_reader_url(&client, &conn, &cached.book_id)?;
            }
            return Ok(json!({
                "ok": true,
                "cached": true,
                "book_id": cached.book_id,
                "description": cached.description,
                "comments": cached.comments,
                "reader_url": reader_url,
            }));
        }
    }

    // 没有现成 book_id：按书名 + 作者搜一次，取最匹配的一张卡。
    let book_id = if book_id_in.trim().is_empty() {
        let cards = client
            .search(&title)
            .map_err(|e| e.to_string())?;
        pick_book_id(&cards, &title, &author)
    } else {
        book_id_in.trim().to_string()
    };
    if book_id.is_empty() {
        return Ok(json!({
            "ok": true,
            "cached": false,
            "book_id": "",
            "description": "",
            "comments": Value::Array(Vec::new()),
            "reader_url": "",
        }));
    }

    let page_url = format!(
        "{}/book/{}",
        client.base_url().trim_end_matches('/'),
        book_id
    );
    let page_html = client
        .fetch_page_text(&page_url)
        .map_err(|e| e.to_string())?;
    let description = book_detail::parse_zlib_description(&page_html);
    let reader_url = book_detail::parse_zlib_reader_url(&page_html);

    // 评论接口：失败静默退回空列表，不弹错误。
    let comments: Vec<Value> = client
        .fetch_page_text(&format!(
            "{}/papi/comments/book/{}",
            client.base_url().trim_end_matches('/'),
            book_id
        ))
        .ok()
        .and_then(|body| serde_json::from_str::<Value>(&body).ok())
        .map(|value| book_detail::parse_zlib_comments(&value))
        .unwrap_or_default();

    let key = store::content_key(&title, &author);
    if !key.is_empty() {
        let _ = store::save_zlib_content(
            &conn,
            &key,
            &book_id,
            &description,
            &Value::from(comments.clone()),
        );
    }

    Ok(json!({
        "ok": true,
        "cached": false,
        "book_id": book_id,
        "description": description,
        "comments": comments,
        "reader_url": reader_url,
    }))
}

/// 从搜索结果卡片里挑一本：先按作者匹配（同名不同作者不能张冠李戴），
/// 都匹配不上就退回第一张。
fn pick_book_id(cards: &[Value], title: &str, author: &str) -> String {
    let _ = title;
    let cards: Vec<&Value> = cards.iter().collect();
    if !author.trim().is_empty() {
        if let Some(card) = cards.iter().find(|card| {
            let card_author = card
                .get("author")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            !card_author.is_empty() && authors_match(card_author, author)
        }) {
            let id = card_id(card);
            if !id.is_empty() {
                return id;
            }
        }
    }
    cards.first().map(|card| card_id(card)).unwrap_or_default()
}

/// 卡片上的 book id（`<z-bookcard id=…>`）。
fn card_id(card: &Value) -> String {
    card.get("book_id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

/// 作者是否算同一个（去空白、去常见分隔符后整串比较）。
fn authors_match(a: &str, b: &str) -> bool {
    let norm = |raw: &str| -> String {
        raw.chars()
            .filter(|c| !matches!(c, ' ' | '\u{3000}' | '.' | '-' | '/' | '|' | '·'))
            .collect::<String>()
            .to_lowercase()
    };
    let na = norm(a);
    let nb = norm(b);
    !na.is_empty() && na == nb
}

/// 现取在线试读链接（签名 7 天过期，不当长期数据存）。
fn fetch_reader_url(client: &Arc<zlib::ZlibClient>, _conn: &Connection, book_id: &str) -> Result<String, String> {
    let page_url = format!(
        "{}/book/{}",
        client.base_url().trim_end_matches('/'),
        book_id
    );
    Ok(match client.fetch_page_text(&page_url) {
        Ok(html) => book_detail::parse_zlib_reader_url(&html),
        Err(_) => String::new(),
    })
}

// ------------------------------------------------------------------ 同步

/// `zlib.sync`：起后台线程抓数据，立刻返回。真正干活在 `zlib_sync::run`。
fn zlib_sync_start(svc: &AppService, params: &Value) -> Result<Value, String> {
    let trigger = get_opt_str(params, "trigger")?
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "manual".to_string());
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if svc.zlib_sync.is_running() {
        return Ok(json!({"ok": true, "syncing": true, "already": true, "attempt": svc.zlib_sync.current_attempt()}));
    }
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let persisted =
        store::get_state(&conn, crate::zlib_sync::SYNC_STATE_KEY).map_err(|e| e.to_string())?;
    let now = store::now_secs();
    let last_at = persisted
        .as_ref()
        .and_then(|v| v.get("at"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let attempt_at = persisted
        .as_ref()
        .and_then(|v| v.get("attempt_at"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    // 推荐页自动触发：6 小时内成功过、或 10 分钟内刚试过，就不重复抓。
    if trigger == "feed" && !force {
        if last_at > 0.0 && now - last_at < crate::zlib_sync::SYNC_TTL_SECS as f64 {
            return Ok(json!({"ok": true, "syncing": false, "skipped": true}));
        }
        if attempt_at > 0.0 && now - attempt_at < crate::zlib_sync::FEED_RETRY_SECS as f64 {
            return Ok(json!({"ok": true, "syncing": false, "skipped": true}));
        }
    }
    let (_email, password, configured) = load_zlib_creds(svc, &conn)?;
    let client = get_client(svc, &conn, &settings, false)?;
    if !svc.zlib_sync.try_begin() {
        return Ok(json!({"ok": true, "syncing": true, "already": true, "attempt": svc.zlib_sync.current_attempt()}));
    }
    let attempt = svc.zlib_sync.current_attempt();
    let job = crate::zlib_sync::SyncJob {
        db_path: svc.db_path().to_path_buf(),
        data_home: svc.data_home.clone(),
        client,
        password: password.unwrap_or_default(),
        settings,
        logged_in: configured,
        state: svc.zlib_sync.clone(),
    };
    if !crate::zlib_sync::start(job) {
        return Err("启动同步线程失败，请重试".to_string());
    }
    Ok(json!({"ok": true, "syncing": true, "already": false, "attempt": attempt}))
}

/// `zlib.sync_status`：同步进度 / 上次成功时间 / 额度，只读内存与本地状态，不联网。
fn zlib_sync_status(svc: &AppService) -> Result<Value, String> {
    let conn = svc.conn()?;
    let settings = store::load_settings(&conn).map_err(|e| e.to_string())?;
    let persisted =
        store::get_state(&conn, crate::zlib_sync::SYNC_STATE_KEY).map_err(|e| e.to_string())?;
    let now = store::now_secs();
    let last_at = persisted
        .as_ref()
        .and_then(|v| v.get("at"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let attempt_at = persisted
        .as_ref()
        .and_then(|v| v.get("attempt_at"))
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let stored_counts = persisted
        .as_ref()
        .and_then(|v| v.get("counts"))
        .cloned()
        .unwrap_or_else(|| json!({"library": 0, "downloads": 0, "zrecommend": 0, "popular": 0}));
    let stored_failed = persisted
        .as_ref()
        .and_then(|v| v.get("failed"))
        .cloned()
        .unwrap_or_else(|| json!([]));
    let stored_truncated = persisted
        .as_ref()
        .and_then(|v| v.get("truncated"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let live = svc.zlib_sync.snapshot();
    let syncing = live["syncing"].as_bool().unwrap_or(false);
    let quota = svc
        .zlib_quota
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|q| quota_json(&q));
    Ok(json!({
        "ok": true,
        "syncing": syncing,
        "step": live["step"],
        "percent": live["percent"],
        "counts": if syncing { live["counts"].clone() } else { stored_counts },
        "failed": if syncing || !live["failed"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
            live["failed"].clone()
        } else {
            stored_failed
        },
        "truncated": if syncing { live["truncated"].clone() } else { json!(stored_truncated) },
        "attempt": live["attempt"],
        "finished_attempt": live["finished_attempt"],
        "last_at": last_at,
        "age_secs": if last_at > 0.0 { json!((now - last_at).max(0.0)) } else { Value::Null },
        "attempt_age_secs": if attempt_at > 0.0 { json!((now - attempt_at).max(0.0)) } else { Value::Null },
        "sync_done": settings.get("zlib_sync_done").and_then(Value::as_bool).unwrap_or(false),
        "quota": quota,
    }))
}

/// `zlib.search_history`：最近搜索的关键词（开关打开时才会有内容）。
fn zlib_search_history(svc: &AppService, params: &Value) -> Result<Value, String> {
    let conn = svc.conn()?;
    let limit = get_i64_or(params, "limit", 20)?.clamp(1, 100) as usize;
    let items = store::list_search_history(&conn, limit).map_err(|e| e.to_string())?;
    Ok(json!({"ok": true, "items": items}))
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
    // 入参两种写法都收：`items`（带作者 / 封皮 / 格式，新写法）与 `titles`（老写法，保留兼容）。
    let (titles, requests) = parse_download_items(params)?;
    let auto_shelve = get_opt_bool(params, "auto_shelve")?.unwrap_or(true);
    let status = get_opt_str(params, "status")?.unwrap_or_else(|| "want".to_string());
    queue_download(svc, titles, requests, auto_shelve, &status)
}

/// 内部入队一个下载任务（`bookshelf.add{download:true}` 也走这里，不走 FFI）。
///
/// 下载完后：写下载记录（含作者 / 封皮）→ 成功项写书架与书库 → 记「喜欢」→ 扣额度。
/// v3.11：改走串行队列；同「书名 + 作者」已在排队 / 下载中时不重复入队，返回已有 job_id。
pub(crate) fn queue_download(
    svc: &AppService,
    titles: Vec<String>,
    requests: Vec<crate::download_jobs::DownloadRequest>,
    auto_shelve: bool,
    shelve_status: &str,
) -> Result<Value, String> {
    if titles.is_empty() {
        return Err("请提供要下载的书名列表".to_string());
    }
    if titles.len() > 10 {
        return Err("一次最多下载 10 本".to_string());
    }
    let conn = svc.conn()?;
    // 额度只读本地缓存（不联网），用完就直接拒绝，避免点了以后白等。
    if let Some(quota) = cached_quota(svc, &conn) {
        if quota.limit > 0 && quota.remaining <= 0 {
            return Err(crate::download_jobs::QUOTA_EXHAUSTED_MSG.to_string());
        }
    }
    // v3.11：同一本书（书名 + 作者）已在排队 / 下载中 → 直接返回已有 job_id。
    if let Some(existing) = svc.download_queue.find_duplicate_job(&requests) {
        return Ok(json!({"ok": true, "job_id": existing, "queued": 0, "duplicate": true}));
    }
    let job_id = uuid::Uuid::new_v4().simple().to_string();
    let job = build_download_job(
        svc,
        job_id.clone(),
        titles,
        requests,
        auto_shelve,
        shelve_status,
    )?;
    let count = job.titles.len() as i64;
    svc.download_queue.enqueue(job, None);
    Ok(json!({"ok": true, "job_id": job_id, "queued": count}))
}

/// 组装一个可入队的下载任务（新提交与重启续跑共用）。
///
/// 负责：解析设置 / 建客户端 / 备用入口 / 格式偏好 / 额度时间戳，并把任务注册进
/// [`AppService::download_jobs`]（返回带句柄的任务）。
pub(crate) fn build_download_job(
    svc: &AppService,
    job_id: String,
    titles: Vec<String>,
    requests: Vec<crate::download_jobs::DownloadRequest>,
    auto_shelve: bool,
    shelve_status: &str,
) -> Result<crate::download_jobs::DownloadJob, String> {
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
    // 备用入口：last_good 里记的官方域名列表（被反爬诱饵页 / 403 / 503 拦时换一个再试）。
    let mut fallback_bases: Vec<String> = Vec::new();
    if let Some(last) = store::get_state(&conn, "last_good").map_err(|e| e.to_string())? {
        if let Some(domains) = last.get("domains").and_then(Value::as_array) {
            for domain in domains.iter().filter_map(Value::as_str) {
                let normalised = door::normalise_base(domain);
                let candidate = if normalised.is_empty() {
                    let host = door::clean_host(domain);
                    if host.is_empty() {
                        continue;
                    }
                    format!("https://{host}")
                } else {
                    normalised
                };
                let candidate = candidate.trim_end_matches('/').to_string();
                if !candidate.is_empty() && !fallback_bases.contains(&candidate) {
                    fallback_bases.push(candidate);
                }
            }
        }
    }
    let format_order: Vec<String> = settings
        .get("format_priority")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let disabled_formats: Vec<String> = settings
        .get("format_disabled")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let (_email, password, _configured) = load_zlib_creds(svc, &conn)?;
    let quota_stamp = svc
        .zlib_quota
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().map(|q| q.checked_at.clone()))
        .or_else(|| {
            // 冷启动：内存里还没有额度 → 用持久化的 checked_at 作基准
            // （与 `decrement_quota` 内存为空时回退读持久化的口径一致，否则永远对不上、不扣）。
            store::get_state(&conn, "zlib_quota")
                .ok()
                .flatten()
                .and_then(|value| serde_json::from_value::<dailybooks_net::zlib::Quota>(value).ok())
                .map(|q| q.checked_at)
        })
        .unwrap_or_default();
    let handle = crate::download_jobs::insert_job(&svc.download_jobs, &job_id, titles.len());
    Ok(crate::download_jobs::DownloadJob {
        job_id,
        titles: titles.clone(),
        requests,
        auto_shelve,
        shelve_status: shelve_status.to_string(),
        client,
        dest_dir,
        prefer,
        db_path: svc.db_path().to_path_buf(),
        password: password.unwrap_or_default(),
        quota: svc.zlib_quota.clone(),
        quota_stamp,
        handle,
        fallback_bases,
        session: svc.zlib.clone(),
        format_order,
        disabled_formats,
    })
}

/// 重启续跑：读 `download_queue` 表里剩下的行，按 `created_at` 顺序重新入队（状态 `queued`）。
///
/// 每行重建任务（沿用原 job_id）；重建失败（如未登录）时删掉该行并记日志，避免卡在队列里。
pub(crate) fn resume_download_queue(svc: &AppService) {
    // 只读表，读完立刻释放连接：后面 `build_download_job` 要再开连接，
    // 两个连接同时在写库可能互相等锁（WAL 下也会遇到）。
    let rows: Vec<(String, String, bool, String, i64)> = {
        let Ok(conn) = svc.conn() else { return };
        let mut stmt = match conn.prepare(
            "SELECT job_id, items, auto_shelve, status, created_at \
             FROM download_queue ORDER BY created_at ASC",
        ) {
            Ok(stmt) => stmt,
            Err(_) => return,
        };
        let mapped = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)? != 0,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })
            .ok();
        match mapped {
            Some(iter) => iter.filter_map(|r| r.ok()).collect(),
            None => return,
        }
    };
    for (job_id, items, auto_shelve, status, created_at) in rows {
        let requests: Vec<crate::download_jobs::DownloadRequest> =
            serde_json::from_str::<Vec<Value>>(&items)
                .map(|arr| {
                    arr.into_iter()
                        .map(|v| crate::download_jobs::DownloadRequest {
                            title: v.get("title").and_then(Value::as_str).unwrap_or("").to_string(),
                            author: v
                                .get("author")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            cover: v
                                .get("cover")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                            format: v
                                .get("format")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string(),
                        })
                        .filter(|r| !r.title.trim().is_empty())
                        .collect()
                })
                .unwrap_or_default();
        if requests.is_empty() {
            if let Ok(conn) = svc.conn() {
                let _ = conn.execute("DELETE FROM download_queue WHERE job_id = ?1", [&job_id]);
            }
            continue;
        }
        let titles: Vec<String> = requests.iter().map(|r| r.title.clone()).collect();
        match build_download_job(svc, job_id.clone(), titles, requests, auto_shelve, &status) {
            Ok(job) => {
                svc.download_queue.enqueue(job, Some(created_at));
            }
            Err(message) => {
                eprintln!("[下载] 续跑任务 {job_id} 重建失败，已丢弃：{message}");
                if let Ok(conn) = svc.conn() {
                    let _ = conn.execute("DELETE FROM download_queue WHERE job_id = ?1", [&job_id]);
                }
            }
        }
    }
}

/// 解析下载入参：`items:[{title,author,cover,format}]`（新写法）与 `titles:[...]`（老写法）都能收。
///
/// 两者都传时以 `items` 为准（它带了封皮与作者）；只给 `titles` 时作者 / 封皮留空。
fn parse_download_items(
    params: &Value,
) -> Result<(Vec<String>, Vec<crate::download_jobs::DownloadRequest>), String> {
    let mut titles: Vec<String> = Vec::new();
    let mut requests: Vec<crate::download_jobs::DownloadRequest> = Vec::new();
    if let Some(items_val) = params.get("items") {
        let arr = items_val.as_array().ok_or_else(|| "参数 items 必须是数组".to_string())?;
        for (idx, value) in arr.iter().enumerate() {
            let obj = value
                .as_object()
                .ok_or_else(|| format!("参数 items 的第 {} 项必须是对象", idx + 1))?;
            let title = obj
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if title.is_empty() {
                continue;
            }
            let request = crate::download_jobs::DownloadRequest {
                title: title.to_string(),
                author: obj
                    .get("author")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                cover: obj
                    .get("cover")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                format: obj
                    .get("format")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .trim_start_matches('.')
                    .to_ascii_lowercase(),
            };
            titles.push(request.title.clone());
            requests.push(request);
        }
    }
    // 只有 `titles` 时按老写法补：作者 / 封皮留空，由下载完成后按书名找。
    if requests.is_empty() {
        let arr = params
            .get("titles")
            .ok_or_else(|| "请提供要下载的书名列表".to_string())?
            .as_array()
            .ok_or_else(|| "参数 titles 必须是字符串数组".to_string())?;
        for (idx, value) in arr.iter().enumerate() {
            let text = value
                .as_str()
                .ok_or_else(|| format!("参数 titles 的第 {} 项必须是字符串", idx + 1))?;
            let trimmed = text.trim();
            if trimmed.is_empty() {
                continue;
            }
            titles.push(trimmed.to_string());
            // v3.11 去重按「书名 + 作者」：titles-only 老写法也要把书名放进请求，
            // 否则 `find_duplicate_job` 会把空书名当成相同书，误判去重。
            let mut request = crate::download_jobs::DownloadRequest::default();
            request.title = trimmed.to_string();
            requests.push(request);
        }
    }
    if titles.is_empty() {
        return Err("请提供要下载的书名列表".to_string());
    }
    if titles.len() > 10 {
        return Err("一次最多下载 10 本".to_string());
    }
    Ok((titles, requests))
}

/// `download.status`：查后台下载任务的进度与结果。
fn download_status(svc: &AppService, params: &Value) -> Result<Value, String> {
    let job_id = require_str(params, "job_id", "缺少下载任务号 job_id")?;
    crate::download_jobs::snapshot(&svc.download_jobs, &svc.download_queue, &job_id)
        .ok_or_else(|| "下载任务不存在或已过期，请重新点下载".to_string())
}

/// `download.queue`：列出「下载中 / 排队中 / 最近结束」的任务。
fn download_queue(svc: &AppService, _params: &Value) -> Result<Value, String> {
    let queue = &svc.download_queue;
    let mut running: Vec<Value> = Vec::new();
    let mut queued: Vec<Value> = Vec::new();
    // 运行中的在前、排队的按顺序。
    if let Some(running_id) = queue.running_id() {
        if let Some(item) = queue_item(svc, &running_id) {
            running.push(item);
        }
    }
    for job_id in queue.pending_ids() {
        if let Some(item) = queue_item(svc, &job_id) {
            queued.push(item);
        }
    }
    // 最近结束：任务表里已结束的，按入队时间倒序，最多 10 条。
    let mut recent: Vec<Value> = Vec::new();
    if let Ok(map) = svc.download_jobs.lock() {
        let mut entries: Vec<_> = map.iter().filter_map(|(job_id, handle)| {
            let state = handle.lock().ok()?.clone();
            if state.queued || state.running {
                return None;
            }
            queue_item_from_state(svc, job_id, &state).map(|item| (state.created_at, item))
        }).collect();
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        recent = entries.into_iter().take(10).map(|(_, item)| item).collect();
    }
    Ok(json!({"ok": true, "running": running, "queued": queued, "recent": recent}))
}

/// `download.cancel`：取消一个任务（排队中立即失败；下载中下完当前本停止）。
fn download_cancel(svc: &AppService, params: &Value) -> Result<Value, String> {
    let job_id = require_str(params, "job_id", "缺少下载任务号 job_id")?;
    match svc.download_queue.cancel(&job_id) {
        crate::download_jobs::CancelOutcome::Queued => Ok(json!({"ok": true, "state": "failed"})),
        crate::download_jobs::CancelOutcome::Running => Ok(json!({"ok": true, "state": "running"})),
        crate::download_jobs::CancelOutcome::NotFound => {
            Err("下载任务不存在或已过期".to_string())
        }
    }
}

/// 组装 `download.queue` 的一项（按 job_id 从队列 / 任务表取当前状态）。
fn queue_item(svc: &AppService, job_id: &str) -> Option<Value> {
    let state = {
        let map = svc.download_jobs.lock().ok()?;
        let handle = map.get(job_id)?.clone();
        let state = handle.lock().ok()?.clone();
        state
    };
    queue_item_from_state(svc, job_id, &state)
}

/// 组装 `download.queue` 的一项（给定任务号与状态快照）。
fn queue_item_from_state(
    svc: &AppService,
    job_id: &str,
    state: &crate::download_jobs::JobState,
) -> Option<Value> {
    // 书名：排队 / 运行中用请求里的（还没有结果）；结束后用结果里的。
    let titles: Vec<Value> = if state.queued || state.running {
        svc.download_queue
            .job_titles(job_id)
            .into_iter()
            .map(Value::String)
            .collect()
    } else {
        state
            .results
            .iter()
            .filter_map(|item| item.get("title").cloned())
            .collect()
    };
    // 作者（与 `titles` 下标对齐）：客户端按「书名 + 作者」匹配书架条目。
    let authors: Vec<Value> = if state.queued || state.running {
        svc.download_queue
            .job_authors(job_id)
            .into_iter()
            .map(Value::String)
            .collect()
    } else {
        state
            .results
            .iter()
            .map(|item| {
                Value::String(
                    item.get("author")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                )
            })
            .collect()
    };
    let state_name = if state.queued {
        "queued"
    } else if state.running {
        "running"
    } else if state.ok_count == 0 && state.total > 0 {
        "failed"
    } else {
        "done"
    };
    let progress = if state.total == 0 {
        1.0
    } else {
        (state.done as f64 / state.total as f64).min(1.0)
    };
    // 失败时优先给单本的具体原因（例如「打开详情页失败（HTTP 517）」），
    // 没有再用整批的通用文案（「下载失败，请检查网络或稍后重试」）。
    let error_text = if state_name == "failed" {
        state
            .results
            .iter()
            .filter_map(|item| item.get("error").and_then(Value::as_str))
            .map(str::trim)
            .find(|text| !text.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| state.error.clone())
    } else {
        state.error.clone()
    };
    Some(json!({
        "job_id": job_id,
        "titles": titles,
        "authors": authors,
        "state": state_name,
        "position": svc.download_queue.position_of(job_id),
        "done": state.done,
        "total": state.total,
        "ok_count": state.ok_count,
        "progress": progress,
        "error": error_text,
        "created_at": state.created_at,
    }))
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
    let wait = if wait_raw <= 0 {
        180
    } else {
        wait_raw.min(600)
    } as u64;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppService;
    use std::sync::Mutex;

    /// 并发测试串行化：`AppService::new` 会改写全局 `DAILY_BOOKS_HOME`。
    static TEST_LOCK: Mutex<()> = Mutex::new(());

    fn service() -> (AppService, std::sync::MutexGuard<'static, ()>) {
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        let svc = AppService::new(Some(dir.path().to_path_buf()))
            .expect("创建测试服务失败");
        // v3.11：队列默认用真实下载逻辑（会联网）；测试换成不联网的替身。
        svc.download_queue
            .set_runner(crate::download_jobs::noop_runner());
        Box::leak(Box::new(dir));
        (svc, guard)
    }

    /// 离线写入「已登录过的额度」：不联网，直接落 `door_state` 与密钥。
    fn seed_quota(svc: &AppService, checked_at: &str, used: i64, remaining: i64) {
        let conn = svc.conn().expect("连接数据库失败");
        let key = svc.secret_key_path();
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_EMAIL, "t@example.com")
            .expect("写邮箱失败");
        store::set_secret_with_key(&conn, &key, SECRET_ZLIB_PASSWORD, "secret")
            .expect("写密码失败");
        store::set_state(
            &conn,
            "zlib_quota",
            &json!({
                "used": used,
                "limit": 10,
                "remaining": remaining,
                "reset_text": "明日 0 点",
                "checked_at": checked_at,
            }),
        )
        .expect("写额度失败");
    }

    #[test]
    fn app_service_loads_persisted_quota_into_memory() {
        // 先在一个数据目录里写下额度，再用同一个目录新建服务（模拟重启）。
        let guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().expect("创建临时数据目录失败");
        {
            let svc = AppService::new(Some(dir.path().to_path_buf())).expect("创建服务失败");
            seed_quota(&svc, "2026-12-27 09:00", 1, 9);
        }
        // 重启：内存额度应从持久化读回来。
        let svc = AppService::new(Some(dir.path().to_path_buf())).expect("重启服务失败");
        let in_memory = svc.zlib_quota.lock().unwrap().clone();
        assert_eq!(
            in_memory.as_ref().map(|q| q.remaining),
            Some(9),
            "启动时要把额度读进内存"
        );
        assert_eq!(
            in_memory.as_ref().map(|q| q.checked_at.clone()),
            Some("2026-12-27 09:00".to_string()),
            "检查时间要一起读回来（扣减靠它判账号）"
        );
        drop(guard);
    }

    #[test]
    fn zlib_status_quota_falls_back_to_persisted() {
        let (svc, _guard) = service();
        // 冷启动（未登录）时 quota 回退读持久化，不是 null。
        seed_quota(&svc, "2026-12-27 09:00", 2, 8);
        let v = svc.dispatch("zlib.status", &json!({}));
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(
            v["quota"]["remaining"], 8,
            "未登录也要能读到持久化额度：{v}"
        );
    }

    #[test]
    fn download_run_accepts_items_with_cover_and_author() {
        let (svc, _guard) = service();
        seed_quota(&svc, "2026-12-27 09:00", 0, 10);
        let v = svc.dispatch(
            "download.run",
            &json!({
                "items": [
                    {"title": "斗破苍穹", "author": "天蚕土豆", "cover": "https://img.example/a.jpg", "format": "epub"},
                    {"title": "  ", "author": "空标题应跳过"}
                ]
            }),
        );
        assert_eq!(v["ok"], true, "{v}");
        assert!(v["job_id"].as_str().is_some(), "应有 job_id");
        assert_eq!(v["queued"], 1, "空标题项要跳过：{v}");

        // 老写法（只给 titles）仍然可用。
        let old = svc.dispatch("download.run", &json!({"titles": ["剑来"]}));
        assert_eq!(old["ok"], true, "老写法要兼容：{old}");
        assert_eq!(old["queued"], 1);
        assert!(svc.download_jobs.lock().unwrap().len() >= 2, "两批任务都应入表");
    }

    #[test]
    fn download_run_items_invalid_is_chinese_error() {
        let (svc, _guard) = service();
        let v = svc.dispatch("download.run", &json!({"items": "不是数组"}));
        assert_eq!(v["ok"], false);
        assert!(v["error"].as_str().unwrap().contains("items"));
        let v2 = svc.dispatch("download.run", &json!({}));
        assert_eq!(v2["ok"], false, "两个入参都不给应报错");
        // 全空标题项按「没有可下载的书」处理，报中文错误。
        let v3 = svc.dispatch("download.run", &json!({"items": [{"title": "  "}]}));
        assert_eq!(v3["ok"], false, "{v3}");
        assert!(
            v3["error"].as_str().unwrap().contains("书名"),
            "错误要中文说明：{v3}"
        );
    }

    #[test]
    fn download_status_is_three_state_with_cover_and_quota() {
        let (svc, _guard) = service();
        // 不存在的任务号：中文错误。
        let missing = svc.dispatch("download.status", &json!({"job_id": "没有这个"}));
        assert_eq!(missing["ok"], false, "{missing}");
        // 摆一个已完成的部分成功任务，验证字段齐全。
        let job_id = "dl-test";
        let handle = crate::download_jobs::insert_job(&svc.download_jobs, job_id, 2);
        {
            let mut state = handle.lock().unwrap();
            state.running = false;
            state.done = 2;
            state.ok_count = 1;
            state.quota_remaining = Some(8);
            state.results = vec![
                json!({"ok": true, "title": "斗破苍穹", "cover": "https://img.example/a.jpg", "error": ""}),
                json!({"ok": false, "title": "无源书", "cover": "", "error": "没有可下载的版本"}),
            ];
        }
        let v = svc.dispatch("download.status", &json!({"job_id": job_id}));
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["state"], "done", "部分成功应是 done：{v}");
        assert_eq!(v["progress"], 1.0);
        assert_eq!(v["ok_count"], 1);
        assert_eq!(v["quota_remaining"], 8, "要带剩余额度");
        assert_eq!(v["total"], 2);
        assert_eq!(v["results"][0]["cover"], "https://img.example/a.jpg");
        assert_eq!(v["results"][1]["error"], "没有可下载的版本");

        // 一本都没成功时是 failed。
        let handle2 = crate::download_jobs::insert_job(&svc.download_jobs, "dl-failed", 1);
        {
            let mut state = handle2.lock().unwrap();
            state.running = false;
            state.done = 1;
            state.ok_count = 0;
            state.results =
                vec![json!({"ok": false, "title": "找不到", "error": "搜索不到这本书"})];
        }
        let failed = svc.dispatch("download.status", &json!({"job_id": "dl-failed"}));
        assert_eq!(failed["state"], "failed", "全部失败应是 failed：{failed}");
        assert_eq!(failed["quota_remaining"], Value::Null, "没扣额度时为空");

        // 运行中：state=running，进度按已完成本数算。
        let handle3 = crate::download_jobs::insert_job(&svc.download_jobs, "dl-running", 5);
        {
            let mut state = handle3.lock().unwrap();
            state.running = true;
            state.done = 2;
            state.results = vec![json!({"ok": true, "title": "下一本"})];
        }
        let running = svc.dispatch("download.status", &json!({"job_id": "dl-running"}));
        assert_eq!(running["state"], "running", "{running}");
        assert_eq!(running["progress"], 0.4, "进度按完成本数算");
        assert_eq!(running["current"], "下一本", "运行中要给出正在下的书名");
    }

    #[test]
    fn download_status_reports_queued_and_position() {
        let (svc, _guard) = service();
        seed_quota(&svc, "2026-12-29 09:00", 0, 10);
        // 用阻塞 runner：A 运行中、B 排队中。
        let gate = crate::download_jobs::new_gate();
        svc.download_queue
            .set_runner(crate::download_jobs::blocking_runner(
                std::sync::mpsc::channel().0,
                gate.clone(),
            ));
        let a = svc.dispatch("download.run", &json!({"titles": ["书A"]}));
        let b = svc.dispatch("download.run", &json!({"titles": ["书B"]}));
        let a_id = a["job_id"].as_str().unwrap().to_string();
        let b_id = b["job_id"].as_str().unwrap().to_string();
        crate::download_jobs::wait_until(|| {
            svc.download_queue.running_id().as_deref() == Some(a_id.as_str())
        });
        // A 运行中：state=running、position=0、current=正在下的这本。
        let sa = svc.dispatch("download.status", &json!({"job_id": a_id}));
        assert_eq!(sa["state"], "running", "{sa}");
        assert_eq!(sa["position"], 0, "{sa}");
        assert_eq!(sa["current"], "书A", "{sa}");
        // B 排队：state=queued、position=1。
        let sb = svc.dispatch("download.status", &json!({"job_id": b_id}));
        assert_eq!(sb["state"], "queued", "{sb}");
        assert_eq!(sb["position"], 1, "{sb}");
        crate::download_jobs::open_gate(&gate);
        crate::download_jobs::wait_until(|| svc.download_queue.running_id().is_none());
    }

    #[test]
    fn download_queue_lists_running_queued_recent() {
        let (svc, _guard) = service();
        seed_quota(&svc, "2026-12-29 09:00", 0, 10);
        let gate = crate::download_jobs::new_gate();
        svc.download_queue
            .set_runner(crate::download_jobs::blocking_runner(
                std::sync::mpsc::channel().0,
                gate.clone(),
            ));
        let a = svc.dispatch("download.run", &json!({"titles": ["书A"]}));
        let b = svc.dispatch("download.run", &json!({"titles": ["书B"]}));
        let a_id = a["job_id"].as_str().unwrap().to_string();
        let b_id = b["job_id"].as_str().unwrap().to_string();
        crate::download_jobs::wait_until(|| {
            svc.download_queue.running_id().as_deref() == Some(a_id.as_str())
        });
        // 造一个「最近结束」的任务：直接放进任务表。
        let handle = crate::download_jobs::insert_job(&svc.download_jobs, "dl-recent", 1);
        {
            let mut state = handle.lock().unwrap();
            state.running = false;
            state.queued = false;
            state.done = 1;
            state.ok_count = 1;
            state.created_at = 1000;
            state.results = vec![json!({"ok": true, "title": "书C"})];
        }
        let v = svc.dispatch("download.queue", &json!({}));
        assert_eq!(v["ok"], true, "{v}");
        assert_eq!(v["running"][0]["job_id"], a_id, "{v}");
        assert_eq!(v["running"][0]["state"], "running", "{v}");
        assert_eq!(v["queued"][0]["job_id"], b_id, "{v}");
        assert_eq!(v["queued"][0]["state"], "queued", "{v}");
        assert_eq!(v["queued"][0]["position"], 1, "{v}");
        assert_eq!(v["recent"][0]["job_id"], "dl-recent", "{v}");
        assert_eq!(v["recent"][0]["state"], "done", "{v}");
        crate::download_jobs::open_gate(&gate);
        crate::download_jobs::wait_until(|| svc.download_queue.running_id().is_none());
    }

    #[test]
    fn download_queue_recent_failure_reports_specific_book_error() {
        let (svc, _guard) = service();
        let handle = crate::download_jobs::insert_job(&svc.download_jobs, "dl-fail", 1);
        {
            let mut state = handle.lock().unwrap();
            state.running = false;
            state.queued = false;
            state.done = 1;
            state.total = 1;
            state.ok_count = 0;
            state.results = vec![json!({
                "ok": false,
                "title": "书A",
                "error": "下载失败：打开详情页失败（HTTP 517）",
            })];
            state.error = "下载失败，请检查网络或稍后重试".to_string();
        }
        let v = svc.dispatch("download.queue", &json!({}));
        let recent = v["recent"].as_array().expect("recent 应是数组");
        let item = recent
            .iter()
            .find(|item| item["job_id"] == "dl-fail")
            .expect("最近结束里应有这个失败任务");
        assert_eq!(item["state"], "failed", "{item}");
        assert_eq!(
            item["error"], "下载失败：打开详情页失败（HTTP 517）",
            "失败原因要用单本的具体错误，而不是整批的通用文案：{item}"
        );
    }

    #[test]
    fn download_cancel_rejects_unknown_job_in_chinese() {
        let (svc, _guard) = service();
        let v = svc.dispatch("download.cancel", &json!({"job_id": "不存在"}));
        assert_eq!(v["ok"], false, "{v}");
        assert_eq!(v["error"], "下载任务不存在或已过期", "{v}");
        // 缺 job_id：中文错误。
        let v2 = svc.dispatch("download.cancel", &json!({}));
        assert_eq!(v2["ok"], false, "{v2}");
        assert!(
            v2["error"].as_str().unwrap().contains("job_id"),
            "{v2}"
        );
    }
}
