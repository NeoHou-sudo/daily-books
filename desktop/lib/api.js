// 统一后端调用入口：Tauri 环境走 IPC，浏览器环境走内存 mock。
// 约定：call 永远不抛异常；成功 {ok:true,...}，失败 {ok:false,error:"中文说明"}。

/** 是否运行在 Tauri WebView 中。 */
export function isTauri() {
  return typeof window !== 'undefined'
    && !!window.__TAURI_INTERNALS__
    && typeof window.__TAURI_INTERNALS__.invoke === 'function';
}

/** 是否强制 mock：URL 查询参数 ?mock=1（例如 http://localhost:8080/index.html?mock=1#/books）。 */
export function isMockForced() {
  if (typeof location === 'undefined') return false;
  try {
    const search = new URLSearchParams(location.search || '');
    if (search.get('mock') === '1') return true;
    // 也兼容把 ?mock=1 写在 hash 里的情况：#/books?mock=1
    const hash = String(location.hash || '');
    const idx = hash.indexOf('?');
    if (idx >= 0) {
      const hq = new URLSearchParams(hash.slice(idx + 1));
      if (hq.get('mock') === '1') return true;
    }
  } catch {
    // ignore
  }
  return false;
}

/** 当前是否使用 mock 数据。 */
export function isMockMode() {
  return isMockForced() || !isTauri();
}

/** 环境说明：tauri | mock */
export function apiMode() {
  if (isMockMode()) return 'mock';
  return 'tauri';
}

function toErrorObject(err) {
  if (err && typeof err === 'object' && typeof err.error === 'string') {
    return { ok: false, error: err.error };
  }
  const msg = err && typeof err.message === 'string' ? err.message : String(err ?? '未知错误');
  return { ok: false, error: msg };
}

function normalizeResponse(res) {
  if (res && typeof res === 'object' && !Array.isArray(res)) {
    if (typeof res.ok === 'boolean') return res;
    return { ok: true, ...res };
  }
  if (res === undefined || res === null) {
    return { ok: true };
  }
  return { ok: true, data: res };
}

/**
 * 调用后端方法。不抛异常。
 * @param {string} method 例如 "books.today"、"settings.update"
 * @param {object} [params]
 * @returns {Promise<object>} 始终返回对象，含 ok 布尔值
 */
export async function call(method, params = {}) {
  const name = String(method ?? '').trim();
  if (!name) return { ok: false, error: '缺少方法名' };
  const args = (params && typeof params === 'object' && !Array.isArray(params)) ? params : {};

  if (isMockMode()) {
    try {
      const mock = await import('./mock.js');
      const res = normalizeResponse(await mock.call(name, args));
      if (typeof res.ok !== 'boolean') res.ok = false;
      if (!res.ok && !res.error) res.error = `调用 ${name} 失败`;
      return res;
    } catch (err) {
      console.error('[api/mock]', name, err);
      return { ok: false, error: `演示数据出错：${toErrorObject(err).error}` };
    }
  }

  try {
    const res = await window.__TAURI_INTERNALS__.invoke('api', { method: name, params: args });
    const out = normalizeResponse(res);
    if (!out.ok && !out.error) out.error = `调用 ${name} 失败`;
    return out;
  } catch (err) {
    console.error('[api/tauri]', name, err);
    return { ok: false, error: `与桌面后端通信失败：${toErrorObject(err).error}` };
  }
}

export { toErrorObject };
export default { call, isTauri, isMockMode, isMockForced, apiMode };
