"""Z-Library 入口发现（只用标准库，不启动 Playwright）。

`discover("auto")` 的优先级：

1. 邮件模块写进 `door_state("mail_address")` 的个人入口（Magic Email 回信里的地址）；
2. 设置里显式填写的 `zlib_base`；
3. `/eapi/info/domains`、`/eapi/info/ok` 手机接口探测（官方 Firefox 扩展用的就是这两个，
   能绕开网页端的人机验证）；
4. 候选镜像逐个探测（抓首页，看内容像不像 Z-Library）；
5. 种子域名（沿用旧项目 bookdoor 的 `config.json`，是 1~4 的候选来源）。

探测一律 `urllib.request` + 8 秒超时 + 最多 8 线程并发；结果写
`door_state("last_good")`，下次优先复用。`current_address()` 带 6 小时缓存，
过期才重新探测，给书单 / 下载模块拼链接用。
"""
from __future__ import annotations

import concurrent.futures
import json
import re
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from datetime import datetime
from typing import Callable

from .. import config
from ..db import get_door_state, set_door_state

PROBE_TIMEOUT = 8.0          # 单个候选的探测超时（秒）
MAX_WORKERS = 8              # 并发探测线程上限
CHUNK_SIZE = 8               # 一批探测几个候选，命中就停
CACHE_TTL = 6 * 3600         # last_good 的复用时间（秒）
METHODS = ("auto", "eapi", "mirror", "mail")
USER_AGENT = "DailyBooks/1.0 (personal library launcher)"

# 种子域名：顺序沿用旧项目 bookdoor/config.json（前面几个是最常用的入口）
SEED_DOMAINS = [
    "z-lib.by",
    "z-library.biz",
    "libb.la",
    "z-library.hn",
    "z-library.la",
    "z-library.qa",
    "z-library.website",
    "zlib.bz",
    "z-lib.gd",
    "z-lib.gl",
    "article.sk",
    "articles.sk",
    "zlib.re",
    "zlib.tw",
    "z-library.sk",
    "z-library.im",
    "z-lib.sk",
    "z-lib.fm",
    "1lib.sk",
    "z-library.gy",
]

# 官方 Z-Access 页面列出的镜像（放在种子域名之后探测）
MIRROR_DOMAINS = [
    "libb.la",
    "proxy.zlibraryproxies.workers.dev",
]

MIRROR_MARKERS = ("z-library", "zlib", "z-lib", "1lib")

_HOST_RE = re.compile(r"(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}")
_URL_RE = re.compile(r"https?://[^\s<>\"'）)】\]]+", re.IGNORECASE)

_discover_lock = threading.Lock()


# ------------------------------------------------------------------ 小工具


def _now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _valid_host(host: str) -> bool:
    return bool(host) and len(host) <= 253 and bool(_HOST_RE.fullmatch(host))


def _clean_host(value) -> str:
    """从主机名或地址里取出合法主机名，非法则返回空串。"""
    host = str(value or "").strip().lower().strip(".")
    if "://" in host:
        try:
            host = (urllib.parse.urlsplit(host).hostname or "").lower().strip(".")
        except ValueError:
            return ""
    return host if _valid_host(host) else ""


def normalise_base(value) -> str:
    """把任意写法收敛成 `https://host`（可带非默认端口，去掉路径与末尾斜杠）。

    `z-lib.by` / `https://z-lib.by/` / `http://127.0.0.1:8080` 都合法。
    """
    raw = str(value or "").strip().strip("<>()[]\"'")
    if not raw:
        return ""
    if "://" not in raw:
        raw = "https://" + raw
    try:
        parts = urllib.parse.urlsplit(raw)
        port = parts.port
    except ValueError:
        return ""
    host = _clean_host(parts.hostname or "")
    if not host:
        return ""
    scheme = parts.scheme.lower() if parts.scheme.lower() in ("http", "https") else "https"
    netloc = host if port in (None, 80, 443) else f"{host}:{port}"
    return f"{scheme}://{netloc}"


def normalise_entry(value) -> str:
    """邮件里给的入口：保留路径与查询串（个人入口靠它们区分），只统一协议与主机。"""
    raw = str(value or "").strip().strip("<>()[]\"'")
    if not raw:
        return ""
    if "://" not in raw:
        raw = "https://" + raw
    try:
        parts = urllib.parse.urlsplit(raw)
    except ValueError:
        return ""
    host = _clean_host(parts.hostname or "")
    if not host:
        return ""
    path = parts.path if parts.path not in ("", "/") else ""
    query = f"?{parts.query}" if parts.query else ""
    return f"https://{host}{path}{query}"


def _short_error(exc: BaseException) -> str:
    """给用户看的一句中文原因（不含任何凭据）。"""
    if isinstance(exc, urllib.error.HTTPError):
        return f"HTTP {exc.code}"
    if isinstance(exc, urllib.error.URLError):
        reason = exc.reason
        return f"连接失败：{getattr(reason, 'strerror', None) or reason}"
    text = str(exc).strip()
    if not text or "timed out" in text.lower():
        return "连接超时"
    return text[:120]


def _age_seconds(state: dict) -> float:
    """缓存多久之前写的；判断不出来就当过期。"""
    stamp = state.get("checked_ts")
    if isinstance(stamp, (int, float)) and stamp > 0:
        return time.time() - float(stamp)
    try:
        parsed = datetime.fromisoformat(str(state.get("checked_at") or ""))
    except ValueError:
        return CACHE_TTL + 1
    return time.time() - parsed.timestamp()


def _cached_state() -> dict:
    state = get_door_state("last_good") or {}
    return state if isinstance(state, dict) else {}


def _saved_mail_entry() -> str:
    state = get_door_state("mail_address") or {}
    if not isinstance(state, dict):
        return ""
    return normalise_entry(state.get("address") or "")


# ------------------------------------------------------------------ 探测


def _http_get(url: str, timeout: float, read_bytes: int) -> tuple[int, str, str]:
    """GET 一个地址，返回 (状态码, 正文片段, 最终主机名)。"""
    request = urllib.request.Request(
        url,
        headers={
            "User-Agent": USER_AGENT,
            "Accept": "text/html,application/json;q=0.9,*/*;q=0.8",
            "Accept-Encoding": "identity",
            "Accept-Language": "zh-CN,zh;q=0.9,en;q=0.8",
        },
    )
    with urllib.request.urlopen(request, timeout=timeout) as response:
        body = response.read(read_bytes)
        status = response.getcode() or 0
        final_host = _clean_host(urllib.parse.urlsplit(response.geturl()).hostname or "")
    return status, body.decode("utf-8", "replace"), final_host


def _fetch_json(url: str, timeout: float) -> tuple[dict, str]:
    """GET 一个 JSON 接口，返回 (对象, 最终主机名)。"""
    status, text, final_host = _http_get(url, timeout, 2_000_000)
    if status >= 400:
        raise urllib.error.HTTPError(url, status, f"HTTP {status}", None, None)  # type: ignore[arg-type]
    payload = json.loads(text)
    if not isinstance(payload, dict):
        raise ValueError("接口没有返回 JSON 对象")
    return payload, final_host


def _probe_eapi(host: str, timeout: float = PROBE_TIMEOUT) -> dict:
    """用手机接口确认入口可用：先 `/eapi/info/domains`（顺带拿到官方域名清单），
    不行再退到官方 Firefox 扩展用的 `/eapi/info/ok`。"""
    started = time.monotonic()
    result = {"host": host, "ok": False, "domains": [], "final_host": host, "error": ""}
    try:
        domains: list[str] = []
        final_host = host
        try:
            payload, final_host = _fetch_json(f"https://{host}/eapi/info/domains", timeout)
            if str(payload.get("success")) != "1" or not isinstance(payload.get("domains"), list):
                raise ValueError("接口没有返回域名清单")
            for item in payload.get("domains", []):
                if not isinstance(item, dict):
                    continue
                domain = _clean_host(item.get("domain") or "")
                if domain and item.get("contentAvailable", True):
                    domains.append(domain)
            if not domains:
                raise ValueError("域名清单为空")
        except Exception:
            payload, final_host = _fetch_json(f"https://{host}/eapi/info/ok", timeout)
            if str(payload.get("success")) != "1":
                raise ValueError("接口表示不可用")
        result.update(
            ok=True,
            domains=list(dict.fromkeys(domains)),
            final_host=final_host or host,
            latency_ms=int((time.monotonic() - started) * 1000),
        )
    except Exception as exc:
        result["error"] = _short_error(exc)
    return result


def _probe_mirror(host: str, timeout: float = PROBE_TIMEOUT) -> dict:
    """镜像探测：能抓到首页、且页面内容像 Z-Library，就算这个镜像活着。"""
    started = time.monotonic()
    result = {"host": host, "ok": False, "domains": [], "final_host": host, "error": ""}
    try:
        status, text, final_host = _http_get(f"https://{host}/", timeout, 200_000)
        if status >= 400:
            raise ValueError(f"HTTP {status}")
        lowered = text.lower()
        if not any(marker in lowered for marker in MIRROR_MARKERS):
            raise ValueError("页面不像 Z-Library")
        result.update(
            ok=True,
            final_host=final_host or host,
            latency_ms=int((time.monotonic() - started) * 1000),
        )
    except Exception as exc:
        result["error"] = _short_error(exc)
    return result


def _probe_reachable(url: str, timeout: float = PROBE_TIMEOUT) -> dict:
    """轻量可达性检查：拿到任何 HTTP 响应就算通（个人入口要登录，不查内容）。

    只有连不上、或明确 404/410（个人入口过期）才算失效；403/503 是 Z-Library
    常见的人机验证，不代表入口坏了。
    """
    started = time.monotonic()
    result = {
        "host": _clean_host(urllib.parse.urlsplit(url).hostname or ""),
        "ok": False, "domains": [], "final_host": "", "error": "",
    }
    try:
        status, _text, final_host = _http_get(url, timeout, 4096)
        result.update(
            ok=True,
            final_host=final_host or result["host"],
            latency_ms=int((time.monotonic() - started) * 1000),
        )
    except urllib.error.HTTPError as exc:
        # Z-Library 的网页面对非浏览器客户端常年回 403/503（人机验证），
        # 这只能说明「被挡了」，不能说明入口失效；404/410 才是真的没了。
        result["ok"] = exc.code not in (404, 410)
        result["final_host"] = result["host"]
        result["error"] = "" if result["ok"] else _short_error(exc)
    except Exception as exc:
        result["error"] = _short_error(exc)
    return result


def _probe_many(hosts: list[str], prober: Callable[[str], dict]) -> list[dict]:
    """并发探测（最多 8 线程），返回顺序与输入一致。"""
    if not hosts:
        return []
    results: dict[str, dict] = {}
    with concurrent.futures.ThreadPoolExecutor(max_workers=min(MAX_WORKERS, len(hosts))) as pool:
        futures = {pool.submit(prober, host): host for host in hosts}
        for future in concurrent.futures.as_completed(futures):
            host = futures[future]
            try:
                results[host] = future.result()
            except Exception as exc:  # 兜底：单个候选出错不影响整批
                results[host] = {
                    "host": host, "ok": False, "domains": [],
                    "final_host": "", "error": _short_error(exc),
                }
    return [results[host] for host in hosts if host in results]


def _probe_in_chunks(hosts: list[str], prober: Callable[[str], dict]) -> list[dict]:
    """按顺序小批探测：一批里有一个能用就停，避免一次把所有域名都敲一遍。"""
    results: list[dict] = []
    for start in range(0, len(hosts), CHUNK_SIZE):
        chunk = _probe_many(hosts[start:start + CHUNK_SIZE], prober)
        results.extend(chunk)
        if any(item["ok"] for item in chunk):
            break
    return results


def _candidate_hosts() -> list[str]:
    """探测顺序：上次可用 → 上次拿到的官方域名 → 种子域名 → 镜像。"""
    hosts: list[str] = []
    state = _cached_state()
    for value in (state.get("address"), state.get("host")):
        host = _clean_host(value)
        if host:
            hosts.append(host)
    for value in state.get("domains") or []:
        host = _clean_host(value)
        if host:
            hosts.append(host)
    hosts.extend(SEED_DOMAINS)
    hosts.extend(MIRROR_DOMAINS)
    return [host for host in dict.fromkeys(hosts) if host]


def _extend(candidates: list[str], probed: list[dict]) -> None:
    """把一批探测过的入口补进 candidates（保序去重），方便前端展开查看。"""
    for item in probed:
        url = f"https://{item['host']}"
        if url not in candidates:
            candidates.append(url)


# ------------------------------------------------------------------ 对外接口


def _record(address: str, source: str, candidates: list[str], checked_at: str,
            domains: list[str] | None = None) -> dict:
    """写 `door_state("last_good")` 并返回统一形状。"""
    state = {
        "address": address,
        "source": source,
        "candidates": list(candidates),
        "domains": list(domains or []),
        "checked_at": checked_at,
        "checked_ts": time.time(),
    }
    try:
        set_door_state("last_good", state)
    except Exception:
        pass  # 数据库不可用时不影响本次结果
    return {
        "address": address,
        "source": source,
        "candidates": list(candidates),
        "checked_at": checked_at,
    }


def discover(method: str = "auto") -> dict:
    """找出当前可用的 Z-Library 入口。

    返回 `{"address", "source", "candidates", "checked_at"}`：`source` ∈
    `mail | config | eapi | mirror`；全部失败时 `address` 与 `source` 为空串，
    `candidates` 里仍是试过的地址，方便前端展开查看。
    """
    method = method if method in METHODS else "auto"
    checked_at = _now_iso()
    candidates: list[str] = []

    with _discover_lock:
        # 1. Magic Email 回信里的个人入口
        if method in ("auto", "mail"):
            entry = _saved_mail_entry()
            if entry:
                candidates.append(entry)
                if method == "mail" or _probe_reachable(entry)["ok"]:
                    return _record(entry, "mail", candidates, checked_at)

        settings = config.load_settings()
        hosts = _candidate_hosts()
        base = normalise_base(settings.get("zlib_base") or "")
        base_host = _clean_host(base)
        if base_host and base_host not in hosts:
            hosts.insert(0, base_host)

        # 2. 设置里显式填写的入口
        if base and method in ("auto", "eapi"):
            candidates.append(base)
            if base_host:
                probed = _probe_eapi(base_host)
                if probed["ok"]:
                    return _record(base, "config", candidates, checked_at, probed.get("domains"))

        # 3. eapi 探测
        if method in ("auto", "eapi"):
            probed = _probe_in_chunks(hosts, _probe_eapi)
            _extend(candidates, probed)
            for item in probed:
                if item["ok"]:
                    address = f"https://{item.get('final_host') or item['host']}"
                    return _record(address, "eapi", candidates, checked_at, item.get("domains"))

        # 4. 镜像探测（抓首页）
        if method in ("auto", "mirror"):
            probed = _probe_in_chunks(hosts, _probe_mirror)
            _extend(candidates, probed)
            for item in probed:
                if item["ok"]:
                    address = f"https://{item.get('final_host') or item['host']}"
                    return _record(address, "mirror", candidates, checked_at)

        return {"address": "", "source": "", "candidates": candidates, "checked_at": checked_at}


def current_address() -> str:
    """当前入口（带 6 小时缓存）：缓存过期就重新 `discover()`。

    全部探测失败时退回缓存地址 → 设置里的 `zlib_base` → 第一个种子域名，
    保证调用方（书单、下载）拼出来的链接总有主机名。
    """
    state = _cached_state()
    cached = str(state.get("address") or "").strip()
    if cached and _age_seconds(state) <= CACHE_TTL:
        return cached
    try:
        result = discover("auto")
    except Exception:
        result = {}
    if result.get("address"):
        return result["address"]
    if cached:
        return cached
    return normalise_base(config.load_settings().get("zlib_base") or "") or f"https://{SEED_DOMAINS[0]}"


def cached_entry() -> dict:
    """只读缓存（不发网络请求），给 `/api/zlib/status` 这类读接口用。

    没有缓存就退回设置里的 `zlib_base`，再退回第一个种子域名。
    """
    state = _cached_state()
    address = str(state.get("address") or "").strip()
    if address:
        return {"address": address, "source": str(state.get("source") or "").strip() or "seed"}
    base = normalise_base(config.load_settings().get("zlib_base") or "")
    if base:
        return {"address": base, "source": "config"}
    return {"address": f"https://{SEED_DOMAINS[0]}", "source": "seed"}
