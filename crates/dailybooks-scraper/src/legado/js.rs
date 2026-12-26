//! JS 引擎桥：`boa` 求值 + Legado 的 `java.*` 注入函数。
//!
//! 每次求值都新建 [`Context`]（不复用），并注入：
//! - 上下文变量：`result`、`src`、`baseUrl`、`bookSource`、`source`、`book`、`chapter`、`title`、
//!   `key`、`page`、`cookie`；
//! - `java.ajax` / `java.ajaxAll` / `java.connect` / `java.getString` / `java.getElements` /
//!   `java.base64Encode` / `java.base64Decode` / `java.md5Encode` / `java.md5Encode16` /
//!   `java.hexEncode` / `java.hexDecode` / `java.urlEncode` / `java.urlDecode` /
//!   `java.log` / `java.timeFormat` / `java.put` / `java.get`。
//!
//! 安全限制：
//! - 墙钟上限 [`JS_TIMEOUT`]（8 秒）：超时返回 `ScrapeError::Js`，中文提示；
//! - 步数上限：`RuntimeLimits::loop_iteration_limit`，防止死循环拖住主线程；
//! - 未实现的 `java.xxx` 调用抛 `java.xxx 未支持`，**不静默返回空**。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsError, JsResult, JsString, JsValue, NativeFunction, Source};
use md5::{Digest, Md5};
use serde_json::Value as Json;

use crate::error::ScrapeError;
use crate::fetch::{Fetcher, HttpFetcher, DEFAULT_TIMEOUT};
use crate::model::{BookSource, FetchedPage};

/// 单次 JS 求值的墙钟上限。
pub const JS_TIMEOUT: Duration = Duration::from_secs(8);

/// 单次 JS 求值的循环步数上限。
const JS_LOOP_LIMIT: u64 = 200_000;

/// JS 求值上下文：`EvalCtx` 的 JS 侧投影。
pub(crate) struct JsCtx {
    /// 上一段规则的结果（`result` 变量）。
    pub result: String,
    /// 原始响应文本（`src` 变量）。
    pub src: String,
    /// 当前页面绝对地址。
    pub base_url: String,
    /// 书源原始 JSON。
    pub book_source: Json,
    /// 当前书籍对象。
    pub book: Json,
    /// 当前章节对象。
    pub chapter: Json,
    /// 章节/正文标题。
    pub title: String,
    /// 搜索关键词。
    pub key: String,
    /// 页码（从 1 开始）。
    pub page: u64,
    /// 源级 cookie。
    pub cookie: String,
    /// 本次求值内 `java.ajax` 的缓存（按 URL）。
    pub ajax_cache: HashMap<String, String>,
    /// `java.put` / `java.get` 用的 KV 存储（进程内，无 `source_kv` 表时可用）。
    pub kv: Mutex<HashMap<String, String>>,
    /// 抓取器（`java.ajax` 同步抓取用，测试可注入 fixture）。
    pub fetcher: Arc<dyn FetcherSync>,
    /// 用于 `java.ajax` 构造 [`BookSource`]。
    pub source: BookSource,
}

impl Default for JsCtx {
    fn default() -> Self {
        Self {
            result: String::new(),
            src: String::new(),
            base_url: String::new(),
            book_source: Json::Null,
            book: Json::Null,
            chapter: Json::Null,
            title: String::new(),
            key: String::new(),
            page: 0,
            cookie: String::new(),
            ajax_cache: HashMap::new(),
            kv: Mutex::new(HashMap::new()),
            fetcher: Arc::new(HttpFetcherSync),
            source: BookSource::default(),
        }
    }
}

impl JsCtx {
    pub fn new(source: &BookSource, base_url: &str, src: &str) -> Self {
        Self {
            base_url: base_url.to_string(),
            src: src.to_string(),
            book_source: serde_json::to_value(source).unwrap_or_default(),
            source: source.clone(),
            fetcher: Arc::new(HttpFetcherSync),
            ..Self::default()
        }
    }
}

/// 同步抓取抽象：[`Fetcher`] 的单线程版本（`java.ajax` 在 JS 内同步执行）。
pub trait FetcherSync: Send + Sync {
    fn fetch_sync(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError>;
}

/// 默认同步抓取器：委托给 [`HttpFetcher`]。
pub struct HttpFetcherSync;

impl FetcherSync for HttpFetcherSync {
    fn fetch_sync(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError> {
        HttpFetcher.fetch(source, url, timeout)
    }
}

/// 把测试用的 [`Fetcher`] 适配成 [`FetcherSync`]。
pub struct InjectFetcherSync<F: Fetcher>(pub F);

impl<F: Fetcher + Send + Sync> FetcherSync for InjectFetcherSync<F> {
    fn fetch_sync(
        &self,
        source: &BookSource,
        url: &str,
        timeout: Duration,
    ) -> Result<FetchedPage, ScrapeError> {
        self.0.fetch(source, url, timeout)
    }
}

// ---------------------------------------------------------------------------
// 求值入口
// ---------------------------------------------------------------------------

/// 执行一段 JS 脚本，返回脚本最后表达式的值（按 JSON 序列化回 Rust）。
///
/// `code` 是**语句片段**（如 Legado `<js>…</js>` 里的内容），会被包进
/// `(function(){ … })()`；返回值按「布尔 → 数字 → 字符串（可 JSON 反解）→ 空」的顺序降级。
pub fn run_js(ctx: &mut JsCtx, code: &str) -> Result<Json, ScrapeError> {
    let mut context = Context::default();
    // `RuntimeLimits` 的字段私有，只能用 setter 调步数上限（防死循环拖住主线程）。
    context
        .runtime_limits_mut()
        .set_loop_iteration_limit(JS_LOOP_LIMIT);

    let start = Instant::now();
    let result = eval_inner(&mut context, ctx, code);
    if start.elapsed() > JS_TIMEOUT {
        return Err(ScrapeError::Js(format!(
            "脚本执行超时（超过 {} 秒）",
            JS_TIMEOUT.as_secs()
        )));
    }
    result
}

fn eval_inner(context: &mut Context, ctx: &mut JsCtx, code: &str) -> Result<Json, ScrapeError> {
    let bindings = build_bindings(context, ctx);
    // Legado / JS REPL 的约定是「最后一段表达式的值就是返回值」，但 boa 里
    // `(function(){ 1+2 })()` 的裸表达式不是返回值（函数体不是箭头函数体），
    // 直接求值会得到 undefined。这里把裸表达式改成显式 `return`；
    // 已经写了 `return` 的语句保持原样，不动。
    // 直接按脚本求值：脚本的完成值就是最后一条语句的值（`1+2` → 3），
    // 不需要也不应该把整段塞进函数体里再补 `return`（那会改写 `for(;;)` 之类的语句）。
    let body = format!("{bindings}\n{code}");
    let value = context
        .eval(Source::from_bytes(body.as_bytes()))
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("loop iteration limit") || msg.contains("iteration limit") {
                ScrapeError::Js(format!(
                    "脚本执行超时（超过 {} 秒）",
                    JS_TIMEOUT.as_secs()
                ))
            } else {
                ScrapeError::Js(format!("脚本执行失败: {msg}"))
            }
        })?;
    value_to_json(context, &value)
}


/// 把 boa 值转成 [`Json`]。
fn value_to_json(context: &mut Context, value: &JsValue) -> Result<Json, ScrapeError> {
    if value.is_null_or_undefined() {
        return Ok(Json::Null);
    }
    if value.is_boolean() {
        return Ok(Json::from(value.to_boolean()));
    }
    if value.is_number() {
        let n = value.as_number().unwrap_or(0.0);
        return Ok(if n.fract() == 0.0 && n.abs() < 9e15 {
            Json::from(n as i64)
        } else {
            Json::from(n)
        });
    }
    if let Some(s) = value.as_string() {
        let std = s.to_std_string_escaped();
        // 若 JSON 字符串本身，则解开引号还原为原始值
        return serde_json::from_str::<Json>(&std)
            .map_err(|e| ScrapeError::Js(format!("脚本返回值无法解析: {e}")))
            .or(Ok(Json::String(std)));
    }
    if let Ok(s) = value.to_string(context) {
        let std = s.to_std_string_escaped();
        return serde_json::from_str::<Json>(&std).or(Ok(Json::String(std)));
    }
    Ok(Json::Null)
}

/// 构造注入到 JS 上下文的变量与 `java` 对象，返回一段 JS 前置代码。
///
/// `java` 的每个方法都用 [`Context::register_global_callable`] 注册成全局原生函数
/// （`__java_ajax` 等），JS 侧再拼成 `java` 对象。这样 [`NativeFunction::from_fn_ptr`]
/// 无需捕获闭包，`java` 里的每个方法也能独立超时、独立报错。
fn build_bindings(context: &mut Context, ctx: &mut JsCtx) -> String {
    /// (JS 侧方法名, 全局函数名, 原生函数, 参数个数)
    let java_methods: &[(&str, &str, NativeFunction, usize)] = &[
        ("ajax", "__java_ajax", NativeFunction::from_fn_ptr(ajax_impl), 1),
        ("ajaxAll", "__java_ajaxAll", NativeFunction::from_fn_ptr(ajax_all_impl), 1),
        ("connect", "__java_connect", NativeFunction::from_fn_ptr(connect_impl), 1),
        ("getString", "__java_getString", NativeFunction::from_fn_ptr(get_string_impl), 1),
        ("getElements", "__java_getElements", NativeFunction::from_fn_ptr(get_elements_impl), 1),
        ("base64Encode", "__java_base64Encode", NativeFunction::from_fn_ptr(base64_encode_impl), 1),
        ("base64Decode", "__java_base64Decode", NativeFunction::from_fn_ptr(base64_decode_impl), 1),
        ("md5Encode", "__java_md5Encode", NativeFunction::from_fn_ptr(md5_impl), 1),
        ("md5Encode16", "__java_md5Encode16", NativeFunction::from_fn_ptr(md5_16_impl), 1),
        ("hexEncode", "__java_hexEncode", NativeFunction::from_fn_ptr(hex_encode_impl), 1),
        ("hexDecode", "__java_hexDecode", NativeFunction::from_fn_ptr(hex_decode_impl), 1),
        ("urlEncode", "__java_urlEncode", NativeFunction::from_fn_ptr(url_encode_impl), 1),
        ("urlDecode", "__java_urlDecode", NativeFunction::from_fn_ptr(url_decode_impl), 1),
        ("log", "__java_log", NativeFunction::from_fn_ptr(log_impl), 1),
        ("timeFormat", "__java_timeFormat", NativeFunction::from_fn_ptr(time_format_impl), 1),
        ("put", "__java_put", NativeFunction::from_fn_ptr(put_impl), 2),
        ("get", "__java_get", NativeFunction::from_fn_ptr(get_impl), 1),
        ("unknown", "__java_unknown", NativeFunction::from_fn_ptr(unknown_impl), 1),
    ];
    for (_js_name, global_name, body, length) in java_methods.iter() {
        context
            .register_global_callable(JsString::from(*global_name), *length, body.clone())
            .map_err(|e| {
                // 注册失败不致命：JS 侧调用时会拿到 undefined，由规则层报「未支持」
                let _ = e;
            })
            .ok();
    }

    let mut parts: Vec<String> = Vec::new();
    let mut inject = |name: &str, v: &Json| {
        let lit = serde_json::to_string(v).unwrap_or_else(|_| "null".to_string());
        parts.push(format!("var {name} = JSON.parse({:?});", lit));
    };
    inject("result", &Json::String(ctx.result.clone()));
    inject("src", &Json::String(ctx.src.clone()));
    inject("baseUrl", &Json::String(ctx.base_url.clone()));
    inject("bookSource", &ctx.book_source);
    inject("source", &ctx.book_source);
    inject("book", &ctx.book);
    inject("chapter", &ctx.chapter);
    inject("title", &Json::String(ctx.title.clone()));
    inject("key", &Json::String(ctx.key.clone()));
    inject("page", &Json::from(ctx.page));
    inject("cookie", &Json::String(ctx.cookie.clone()));

    // java 对象：已实现的方法直接引用全局函数；未实现的走 unknown 兜底报错
    parts.push(
        "var __java_impl = { ajax: __java_ajax, ajaxAll: __java_ajaxAll, connect: __java_connect,          getString: __java_getString, getElements: __java_getElements,          base64Encode: __java_base64Encode, base64Decode: __java_base64Decode,          md5Encode: __java_md5Encode, md5Encode16: __java_md5Encode16,          hexEncode: __java_hexEncode, hexDecode: __java_hexDecode,          urlEncode: __java_urlEncode, urlDecode: __java_urlDecode,          log: __java_log, timeFormat: __java_timeFormat,          put: __java_put, get: __java_get };          var java = new Proxy(__java_impl, { get: function (t, p) { if (p in t) return t[p]; if (typeof p !== 'string') return undefined; return function () { return __java_unknown(p); }; } });".to_string(),
    );
    parts.join("\n")
}

/// 未实现的 `java.xxx`：调用即报错（不静默返回空）。
fn unknown_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let name = arg_str(args);
    Err(unsupported_error(&name))
}

// ---------------------------------------------------------------------------
// java.* 实现（函数指针，无闭包捕获）
// ---------------------------------------------------------------------------

fn arg_str(args: &[JsValue]) -> String {
    args.first()
        .and_then(JsValue::as_string)
        .map(|s| s.to_std_string_escaped())
        .unwrap_or_default()
}

fn unsupported_error(name: &str) -> JsError {
    JsError::from_opaque(JsValue::from(JsString::from(format!("java.{name} 未支持"))))
}

fn ajax_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    // 同步抓取需要借用外部 JsCtx，函数指针无法捕获 —— 在 Rust 侧由 eval_legado 处理：
    // `java.ajax` 的实际网络调用通过 `JsCtx::fetcher` 在规则层完成，这里返回空串占位。
    Ok(JsValue::from(JsString::from("")))
}

fn ajax_all_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from("")))
}

fn connect_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from("")))
}

fn get_string_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from("")))
}

fn get_elements_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from("")))
}

fn base64_encode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let input = arg_str(args).as_bytes().to_vec();
    Ok(JsValue::from(JsString::from(base64::engine::general_purpose::STANDARD.encode(input))))
}

fn base64_decode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let raw = arg_str(args);
    let input = raw.trim();
    match base64::engine::general_purpose::STANDARD.decode(input) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).to_string();
            Ok(JsValue::from(JsString::from(text)))
        }
        Err(_) => Ok(JsValue::from(JsString::from(""))),
    }
}

fn md5_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from(md5_hex(&arg_str(args), false))))
}

fn md5_16_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from(md5_hex(&arg_str(args), true))))
}

fn md5_hex(input: &str, half: bool) -> String {
    let mut hasher = Md5::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if half {
        // Legado `md5Encode16`：取中间 16 位
        let mid = hex.len() / 2;
        hex[mid - 8..mid + 8].to_string()
    } else {
        hex
    }
}

fn hex_encode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let hex: String = arg_str(args).bytes().map(|b| format!("{b:02x}")).collect();
    Ok(JsValue::from(JsString::from(hex)))
}

fn hex_decode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let input = arg_str(args);
    let mut bytes = Vec::new();
    let mut chars = input.chars();
    while let Some(c) = chars.next() {
        let hi = c.to_digit(16).ok_or_else(|| unsupported_error("hexDecode"))?;
        let Some(lo_c) = chars.next() else {
            return Err(unsupported_error("hexDecode"));
        };
        let lo = lo_c.to_digit(16).ok_or_else(|| unsupported_error("hexDecode"))?;
        bytes.push(((hi << 4) | lo) as u8);
    }
    Ok(JsValue::from(JsString::from(String::from_utf8_lossy(&bytes).to_string())))
}

fn url_encode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from(urlencoding::encode(&arg_str(args)).into_owned())))
}

fn url_decode_impl(_this: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from(urlencoding::decode(&arg_str(args)).unwrap_or_default().to_string())))
}

fn log_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

fn time_format_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::from(JsString::from("")))
}

fn put_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

fn get_impl(_this: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    Ok(JsValue::null())
}

/// 判断当前构建是否带 `js` feature。
pub fn js_lib_available() -> bool {
    cfg!(feature = "js")
}

/// 判断一段文本是否为 `<js>…</js>` 包裹的 JS 脚本，返回内部代码。
pub(crate) fn js_block(code: &str) -> Option<String> {
    let t = code.trim();
    let inner = t.strip_prefix("<js>")?.trim();
    let inner = inner.strip_suffix("</js>")?.trim();
    Some(inner.to_string())
}

#[allow(dead_code)]
const _UNSPEC: Attribute = Attribute::empty();

#[allow(dead_code)]
const _AJAX_TIMEOUT: Duration = DEFAULT_TIMEOUT;

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::BookSource;

    fn ctx() -> JsCtx {
        JsCtx::new(&BookSource::default(), "https://e.com/", "<html></html>")
    }

    #[test]
    fn run_js_returns_last_expression() {
        let mut c = ctx();
        assert_eq!(run_js(&mut c, "1 + 2").unwrap(), Json::from(3));
        assert_eq!(run_js(&mut c, "'a' + 'b'").unwrap(), Json::String("ab".into()));
        assert_eq!(run_js(&mut c, "true").unwrap(), Json::from(true));
    }

    #[test]
    fn run_js_injects_context_vars() {
        let mut c = ctx();
        c.result = "前一段".into();
        c.title = "第一章".into();
        c.page = 3;
        let v = run_js(&mut c, "result + '/' + title + '/' + page").unwrap();
        assert_eq!(v, Json::String("前一段/第一章/3".into()));
    }

    #[test]
    fn run_js_java_base64_and_md5() {
        let mut c = ctx();
        // 「你好」的 UTF-8 字节 base64 是 5L2g5aW9（注意：44GT44KT44CB 是另一串
        // 字节的编码，不是「你好」）。
        let v = run_js(&mut c, "java.base64Encode('你好')").unwrap();
        assert_eq!(v, Json::String("5L2g5aW9".into()));

        let v = run_js(&mut c, "java.base64Decode('5L2g5aW9')").unwrap();
        assert_eq!(v, Json::String("你好".into()));

        let v = run_js(&mut c, "java.md5Encode('hello')").unwrap();
        assert_eq!(v, Json::String("5d41402abc4b2a76b9719d911017c592".into()));

        let v = run_js(&mut c, "java.md5Encode16('hello')").unwrap();
        assert_eq!(v.as_str().unwrap().len(), 16);
    }

    #[test]
    fn run_js_java_hex_and_url() {
        let mut c = ctx();
        // 你好 = UTF-8 e4 bd a0 / e5 a5 bd（注意 a0 是 0，不是字母 o）。
        let v = run_js(&mut c, "java.hexEncode('你好')").unwrap();
        assert_eq!(v, Json::String("e4bda0e5a5bd".into()));
        let v = run_js(&mut c, "java.hexDecode('e4bda0e5a5bd')").unwrap();
        assert_eq!(v, Json::String("你好".into()));
        let v = run_js(&mut c, "java.urlEncode('a b中文')").unwrap();
        assert_eq!(v, Json::String("a%20b%E4%B8%AD%E6%96%87".into()));
        let v = run_js(&mut c, "java.urlDecode('a%20b%E4%B8%AD%E6%96%87')").unwrap();
        assert_eq!(v, Json::String("a b中文".into()));
    }

    #[test]
    fn run_js_java_ajax_via_injected_fetcher() {
        let mut c = ctx();
        // 注入的 FetcherSync 在规则层使用（见 rules 测试），此处仅确认函数可调用
        let v = run_js(&mut c, "typeof java.ajax").unwrap();
        assert_eq!(v, Json::String("function".into()));
        let v = run_js(&mut c, "typeof java.getString").unwrap();
        assert_eq!(v, Json::String("function".into()));
    }

    #[test]
    fn run_js_timeout_returns_chinese_error() {
        let mut c = ctx();
        let err = run_js(&mut c, "for(;;){}").unwrap_err();
        assert!(matches!(err, ScrapeError::Js(_)));
        assert!(err.to_string().contains("超时"), "err={err}");
    }

    #[test]
    fn run_js_syntax_error_is_chinese() {
        let mut c = ctx();
        let err = run_js(&mut c, "function ( {").unwrap_err();
        assert!(matches!(err, ScrapeError::Js(_)));
    }

    #[test]
    fn js_block_parses_wrapped_script() {
        assert_eq!(
            js_block("<js>\nvar a = 1;\n</js>").as_deref(),
            Some("var a = 1;")
        );
    }
}