//! Daily Books v3 C ABI（Android `.so` 用）。
//!
//! Dart 侧用法：
//! ```dart
//! final ptr = dailybooks_ffi_init(null);               // 可选：指定数据目录，不调用则用默认
//! final out = dailybooks_ffi_call('books.today', '{}'); // 返回 JSON 字符串（malloc 分配）
//! // 读取 out 后调用 dailybooks_ffi_free(out) 释放
//! ```
//! 所有方法（字符串）见 `docs/API_V3.md`；返回永远是 JSON：
//! `{"ok": true, ...}` 或 `{"ok": false, "error": "..."}`。永不 panic，也不会返回 NULL（除非内存耗尽）。

use dailybooks_service::AppService;
use serde_json::{json, Value};
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::sync::{Arc, OnceLock};

static SERVICE: OnceLock<Arc<AppService>> = OnceLock::new();

fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }.to_string_lossy().into_owned()
}

fn into_c_string(text: String) -> *mut c_char {
    // JSON 里可能含 NUL 字节（极少见）；替换掉保证 CString 一定成功。
    let clean = text.replace('\0', "");
    match CString::new(clean) {
        Ok(c) => c.into_raw(),
        Err(_) => CString::new("{\"ok\":false,\"error\":\"编码失败\"}")
            .map(|c| c.into_raw())
            .unwrap_or(std::ptr::null_mut()),
    }
}

fn get_service() -> Result<Arc<AppService>, String> {
    if let Some(svc) = SERVICE.get() {
        return Ok(svc.clone());
    }
    let svc = Arc::new(AppService::new(None)?);
    // 竞争时保留先到的那个；Both equivalent.
    let _ = SERVICE.set(svc.clone());
    Ok(SERVICE.get().cloned().unwrap_or(svc))
}

fn error_json(msg: &str) -> String {
    json!({"ok": false, "error": msg}).to_string()
}

/// 初始化服务（可选）。`data_home` 为空指针时使用默认数据目录。
/// 返回 JSON：`{"ok":true,"data_home":"..."}`。
#[no_mangle]
pub extern "C" fn dailybooks_ffi_init(data_home: *const c_char) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> String {
        if SERVICE.get().is_some() {
            return json!({
                "ok": true,
                "data_home": SERVICE.get().unwrap().data_home().to_string_lossy(),
                "already": true
            })
            .to_string();
        }
        let home = cstr_to_string(data_home);
        let home = if home.trim().is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(home.trim()))
        };
        match AppService::new(home) {
            Ok(svc) => {
                let data_home = svc.data_home().to_string_lossy().into_owned();
                let _ = SERVICE.set(Arc::new(svc));
                json!({"ok": true, "data_home": data_home}).to_string()
            }
            Err(e) => error_json(&e),
        }
    })
    .unwrap_or_else(|_| error_json("初始化时发生内部错误"));
    into_c_string(result)
}

/// 统一方法分发。`method` 如 "books.today"；`params_json` 为 JSON 对象字符串（可为 NULL/空）。
#[no_mangle]
pub extern "C" fn dailybooks_ffi_call(
    method: *const c_char,
    params_json: *const c_char,
) -> *mut c_char {
    let result = std::panic::catch_unwind(|| -> String {
        let method = cstr_to_string(method);
        if method.trim().is_empty() {
            return error_json("method 不能为空");
        }
        let raw = cstr_to_string(params_json);
        let params: Value = if raw.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(&raw) {
                Ok(v) if v.is_object() => v,
                Ok(_) => return error_json("params 必须是 JSON 对象"),
                Err(e) => return error_json(&format!("params JSON 解析失败：{e}")),
            }
        };
        match get_service() {
            Ok(svc) => svc.dispatch(method.trim(), &params).to_string(),
            Err(e) => error_json(&e),
        }
    })
    .unwrap_or_else(|_| error_json("后端内部错误（已捕获）"));
    into_c_string(result)
}

/// 释放 `dailybooks_ffi_call` / `dailybooks_ffi_init` 返回的字符串。
#[no_mangle]
pub extern "C" fn dailybooks_ffi_free(ptr: *mut c_char) {
    if ptr.is_null() {
        return;
    }
    unsafe {
        let _ = CString::from_raw(ptr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_and_call_roundtrip() {
        let dir = std::env::temp_dir().join(format!("db-ffi-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let home = CString::new(dir.to_string_lossy().into_owned()).unwrap();
        let init_ptr = dailybooks_ffi_init(home.as_ptr());
        let init_json: Value =
            serde_json::from_str(unsafe { CStr::from_ptr(init_ptr) }.to_str().unwrap()).unwrap();
        dailybooks_ffi_free(init_ptr);
        assert_eq!(init_json["ok"], true);

        let method = CString::new("settings.get").unwrap();
        let params = CString::new("{}").unwrap();
        let out = dailybooks_ffi_call(method.as_ptr(), params.as_ptr());
        let text = unsafe { CStr::from_ptr(out) }.to_str().unwrap().to_string();
        dailybooks_ffi_free(out);
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["ok"], true);
        assert!(v["settings"]["book_count"].is_number());

        // 未知方法 / 非法 JSON 都返回 ok:false，不崩
        let bad = CString::new("no.such.method").unwrap();
        let out2 = dailybooks_ffi_call(bad.as_ptr(), params.as_ptr());
        let v2: Value =
            serde_json::from_str(unsafe { CStr::from_ptr(out2) }.to_str().unwrap()).unwrap();
        dailybooks_ffi_free(out2);
        assert_eq!(v2["ok"], false);

        let out3 = dailybooks_ffi_call(method.as_ptr(), CString::new("{not json").unwrap().as_ptr());
        let v3: Value =
            serde_json::from_str(unsafe { CStr::from_ptr(out3) }.to_str().unwrap()).unwrap();
        dailybooks_ffi_free(out3);
        assert_eq!(v3["ok"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
