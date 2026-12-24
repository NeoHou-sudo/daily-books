#!/usr/bin/env python3
"""Z-Library 固定入口。

只做一件事：本机的固定地址（http://127.0.0.1:8765/）每次被打开时，
先用 Z-Library 自己的公开手机接口核对一遍候选入口，再 302 跳到当前可用的那个。
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import re
import subprocess
import threading
import time
import urllib.parse
import urllib.request
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent
CACHE_DIR = BASE_DIR / "cache"
CONFIG_FILE = BASE_DIR / "config.json"
STATE_FILE = CACHE_DIR / "state.json"
DISCOVERED_FILE = CACHE_DIR / "discovered.json"
SYNC_SCRIPT = BASE_DIR / "sync_official.py"
SYNC_PYTHON = "/Users/Apple/opt/anaconda3/bin/python3"
USER_AGENT = "BookDoor/1.0 (personal library launcher)"


def now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def valid_hostname(host: str) -> bool:
    if not host or len(host) > 253:
        return False
    return bool(re.fullmatch(r"(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}", host))


def load_config() -> dict:
    with open(CONFIG_FILE, "r", encoding="utf-8") as fh:
        return json.load(fh)


class GatewayManager:
    """从候选入口中找出当前可用者。

    “可用”的判据不是普通网页能不能抓取（它有人机验证），而是它自己的
    /eapi/info/domains 是否返回 Z-Library 的地址清单。这个手机接口被网站
    用来列域名，能避开网页端的验证码，也不依赖某一个网页域名。
    """

    def __init__(self, config: dict):
        self.config = config
        self.candidates: list[str] = []
        for host in config.get("seed_gateways", []):
            self._add_candidate(host)
        self.health: dict[str, dict] = {}
        self.domains: list[str] = []
        self.primary = ""
        self.last_good = ""
        self.updated_at = 0.0
        self.last_error = ""
        self._lock = threading.RLock()
        self._refresh_lock = threading.Lock()
        self._load_state()
        self._load_discovered()

    # -- state ---------------------------------------------------------------

    def _add_candidate(self, host: str) -> str:
        host = (host or "").lower().strip().strip(".")
        if valid_hostname(host) and host not in self.candidates:
            self.candidates.append(host)
        return host

    def _load_state(self) -> None:
        try:
            state = json.loads(STATE_FILE.read_text("utf-8"))
        except Exception:
            return
        for host in state.get("candidates", []):
            if valid_hostname(host):
                self._add_candidate(host)
        health = state.get("health", {})
        if isinstance(health, dict):
            for host, item in health.items():
                if valid_hostname(host) and isinstance(item, dict):
                    self.health[host] = item
        self.domains = [d for d in state.get("domains", []) if valid_hostname(d)]
        self.primary = state.get("primary", "") if valid_hostname(state.get("primary", "")) else ""
        self.last_good = state.get("last_good", "") if valid_hostname(state.get("last_good", "")) else ""
        self.updated_at = float(state.get("updated_at", 0) or 0)
        self.last_error = str(state.get("last_error", ""))[:120]

    def _load_discovered(self) -> None:
        """把 Z-Access 官方页最近列出的域名并进候选表（不改变当前首选）。"""
        try:
            data = json.loads(DISCOVERED_FILE.read_text("utf-8"))
        except Exception:
            return
        for host in data.get("domains", []):
            host = str(host or "").lower().strip(".")
            if valid_hostname(host):
                self._add_candidate(host)

    def _save_state(self) -> None:
        try:
            CACHE_DIR.mkdir(parents=True, exist_ok=True)
            payload = {
                "candidates": self.candidates,
                "health": self.health,
                "domains": self.domains,
                "primary": self.primary,
                "last_good": self.last_good,
                "updated_at": self.updated_at,
                "last_error": self.last_error,
                "saved_at": now_iso(),
            }
            tmp = STATE_FILE.with_suffix(".json.tmp")
            tmp.write_text(json.dumps(payload, ensure_ascii=False, indent=2), "utf-8")
            os.replace(tmp, STATE_FILE)
        except Exception:
            pass

    def snapshot(self) -> dict:
        with self._lock:
            healthy = [host for host in self.candidates if self.health.get(host, {}).get("ok")]
            primary = self.primary if self.primary else (healthy[0] if healthy else "")
            return {
                "ok": bool(primary),
                "primaryHost": primary,
                "url": f"https://{primary}/" if primary else None,
                "checkedAt": self.updated_at,
                "healthyCount": len(healthy),
                "officialDomains": list(self.domains),
                "lastGoodHost": self.last_good,
                "error": self.last_error,
            }

    # -- probes --------------------------------------------------------------

    def _fetch_json(self, host: str, path: str, data: dict | None = None, timeout: float = 5.5) -> tuple[dict, str]:
        url = f"https://{host}{path}"
        body = urllib.parse.urlencode(data).encode("utf-8") if data is not None else None
        headers = {
            "source": "android",
            "Accept": "application/json",
            "Accept-Encoding": "identity",
            "User-Agent": USER_AGENT,
        }
        if body is not None:
            headers["Content-Type"] = "application/x-www-form-urlencoded"
        request = urllib.request.Request(url, data=body, headers=headers)
        with urllib.request.urlopen(request, timeout=timeout) as response:
            payload = response.read(4_000_000)
            final_url = response.geturl()
        value = json.loads(payload.decode("utf-8", "replace"))
        if not isinstance(value, dict):
            raise ValueError("bad json")
        return value, final_url

    def _probe_one(self, host: str, timeout: float = 5.5) -> dict:
        started = time.monotonic()
        try:
            domains: list[str] = []
            final_url = ""
            try:
                payload, final_url = self._fetch_json(host, "/eapi/info/domains", timeout=timeout)
                if str(payload.get("success")) != "1" or not isinstance(payload.get("domains"), list):
                    raise ValueError("not a domain list")
                for item in payload.get("domains", []):
                    if not isinstance(item, dict):
                        continue
                    domain = str(item.get("domain", "")).lower().strip(".")
                    if valid_hostname(domain) and item.get("contentAvailable", True):
                        domains.append(domain)
                if not domains:
                    raise ValueError("empty domain list")
            except Exception:
                # 官方 Firefox 扩展用的就是这个轻量检查；有些入口只回应它。
                ok_payload, final_url = self._fetch_json(host, "/eapi/info/ok", timeout=min(timeout, 4.5))
                if str(ok_payload.get("success")) != "1":
                    raise ValueError("not available")
            final_host = (urllib.parse.urlsplit(final_url).hostname or host).lower().strip(".")
            return {
                "host": host,
                "ok": True,
                "latency_ms": int((time.monotonic() - started) * 1000),
                "checked_at": time.time(),
                "error": "",
                "domains": list(dict.fromkeys(domains)),
                "final_host": final_host if valid_hostname(final_host) else host,
            }
        except Exception as exc:
            return {
                "host": host,
                "ok": False,
                "latency_ms": int((time.monotonic() - started) * 1000),
                "checked_at": time.time(),
                "error": type(exc).__name__,
            }

    def _probe_ok(self, host: str, timeout: float = 4.5) -> dict:
        """点击时的快速检查：沿用官方 Firefox 扩展的 /eapi/info/ok 做法。"""
        started = time.monotonic()
        try:
            payload, final_url = self._fetch_json(host, "/eapi/info/ok", timeout=timeout)
            if str(payload.get("success")) != "1":
                raise ValueError("not available")
            final_host = (urllib.parse.urlsplit(final_url).hostname or host).lower().strip(".")
            return {
                "host": host,
                "ok": True,
                "latency_ms": int((time.monotonic() - started) * 1000),
                "checked_at": time.time(),
                "error": "",
                "domains": [],
                "final_host": final_host if valid_hostname(final_host) else host,
            }
        except Exception as exc:
            return {
                "host": host, "ok": False, "latency_ms": int((time.monotonic() - started) * 1000),
                "checked_at": time.time(), "error": type(exc).__name__,
            }

    def _probe_many(self, hosts: list[str]) -> list[dict]:
        if not hosts:
            return []
        by_host: dict[str, dict] = {}
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(6, len(hosts))) as pool:
            futures = {pool.submit(self._probe_one, host): host for host in hosts}
            for future in concurrent.futures.as_completed(futures):
                host = futures[future]
                try:
                    by_host[host] = future.result(timeout=6)
                except Exception as exc:
                    by_host[host] = {
                        "host": host, "ok": False, "latency_ms": 0,
                        "checked_at": time.time(), "error": type(exc).__name__,
                    }
        return [by_host[host] for host in hosts if host in by_host]

    def _probe_in_chunks(self, hosts: list[str]) -> list[dict]:
        """按顺序小批检查；前一批找到能用的，就不去敲后面的域名。

        候选排序里前面几个是当前最常用、最快的入口（先查这 6 个）。
        同时并发太多请求容易被服务端当成异常流量，所以一批最多 6 个。
        """
        results: list[dict] = []
        for start in range(0, len(hosts), 6):
            chunk = hosts[start:start + 6]
            chunk_results = self._probe_many(chunk)
            results.extend(chunk_results)
            if any(item["ok"] for item in chunk_results):
                break
        return results

    def _record_success(self, result: dict) -> None:
        """记下一个成功的入口，并补上它重定向到的域名。"""
        with self._lock:
            host = result["host"]
            final_host = result.get("final_host") or host
            record = {
                "ok": True,
                "latency_ms": result.get("latency_ms", 0),
                "checked_at": result.get("checked_at", time.time()),
                "error": "",
            }
            self.health[host] = record
            if valid_hostname(final_host):
                self._add_candidate(final_host)
                self.health[final_host] = dict(record)
                self.primary = final_host
            else:
                self.primary = host
            self.last_good = self.primary
            if result.get("domains"):
                self.domains = list(result["domains"])
                for domain in self.domains:
                    self._add_candidate(domain)
            self.updated_at = time.time()
            self.last_error = ""
            self._save_state()

    def refresh(self, preferred: str = "") -> bool:
        """全部候选并发查一遍。返回是否找到可用入口。"""
        if not self._refresh_lock.acquire(timeout=25):
            return bool(self.primary)
        try:
            with self._lock:
                hosts = list(self.candidates)
            results = self._probe_in_chunks(hosts)
            good = [item for item in results if item["ok"]]
            with self._lock:
                for item in results:
                    host = item["host"]
                    self.health[host] = {
                        "ok": item["ok"],
                        "latency_ms": item.get("latency_ms", 0),
                        "checked_at": item.get("checked_at", time.time()),
                        "error": item.get("error", ""),
                    }
                    if item["ok"]:
                        final = item.get("final_host", host)
                        if valid_hostname(final):
                            self._add_candidate(final)
                            self.health[final] = dict(self.health[host])
                if good:
                    want = preferred or self.primary
                    # 首选仍可用就继续用它，否则按候选清单顺序挑第一个。
                    good.sort(key=lambda item: (
                        not ((item.get("final_host") or item["host"]) == want or item["host"] == want),
                        hosts.index(item["host"]) if item["host"] in hosts else 9999,
                    ))
                    chosen = good[0]
                    self.primary = chosen.get("final_host") or chosen["host"]
                    self.last_good = self.primary
                    self.domains = list(chosen.get("domains", [])) or self.domains
                    for domain in self.domains:
                        self._add_candidate(domain)
                    self.last_error = ""
                else:
                    self.last_error = "所有候选入口都没有响应"
                self.updated_at = time.time()
                self._save_state()
                return bool(good)
        finally:
            self._refresh_lock.release()

    def resolve_for_click(self) -> str | None:
        """每次打开固定地址时：先快速核对上次的入口，不行再全量换下一个。"""
        with self._lock:
            host = self.primary or self.last_good
        if host:
            checked = self._probe_ok(host, timeout=4.5)
            if checked["ok"]:
                self._record_success(checked)
                return (checked.get("final_host") or host).lower()
        if self.refresh(preferred=""):
            with self._lock:
                return self.primary or None
        return None


# ---------------------------------------------------------------------------
# 很小的本机 HTTP 服务
# ---------------------------------------------------------------------------

MANAGER: GatewayManager | None = None
SOURCE_SYNC_LOCK = threading.Lock()
SOURCE_SYNC_INTERVAL = 6 * 60 * 60


def sync_official_sources(force: bool = False) -> bool:
    """Occasionally read official Z-Access page with the real Edge browser."""
    if not force:
        try:
            age = time.time() - DISCOVERED_FILE.stat().st_mtime
            if age < SOURCE_SYNC_INTERVAL:
                return False
        except OSError:
            pass
    if not SOURCE_SYNC_LOCK.acquire(blocking=False):
        return False
    try:
        completed = subprocess.run(
            [SYNC_PYTHON, str(SYNC_SCRIPT)],
            cwd=str(BASE_DIR), capture_output=True, text=True, timeout=110,
        )
        if completed.returncode == 0 and MANAGER is not None:
            MANAGER._load_discovered()
            return True
    except Exception:
        pass
    finally:
        SOURCE_SYNC_LOCK.release()
    return False


def source_sync_loop() -> None:
    while True:
        try:
            sync_official_sources()
        except Exception:
            pass
        time.sleep(1800)


def _escape(value) -> str:
    text = str(value or "")
    return text.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace('"', "&quot;")


def unavailable_page(manager: GatewayManager | None) -> bytes:
    domains = (manager.domains if manager else []) or []
    candidates = list(manager.candidates if manager else [])
    last_host = manager.last_good if manager else ""
    shown_hosts: list[str] = []
    for host in [*domains[:6], *[h for h in candidates if h == "libb.la"]]:
        if host and host not in shown_hosts:
            shown_hosts.append(host)
    mirror_links = "".join(
        f'<a class="big-link" href="https://{_escape(host)}/" target="_blank" rel="noopener noreferrer">{_escape(host)} ↗</a>'
        for host in shown_hosts if host == "libb.la"
    ) or '<span class="muted">这一会儿官方镜像也没回应。</span>'
    domain_links = "".join(
        f'<a class="link-chip" href="https://{_escape(host)}/" target="_blank" rel="noopener noreferrer">{_escape(host)}</a>'
        for host in shown_hosts if host != "libb.la"
    )
    all_links = "".join(
        f'<a class="link-chip" href="https://{_escape(host)}/" target="_blank" rel="noopener noreferrer">{_escape(host)}</a>'
        for host in candidates
    )
    email_href = (
        "mailto:blackbox@z-library.so"
        "?subject=Z-Library%20access"
        "&body=Hello%2C%20please%20send%20me%20my%20access%20link.%20Thank%20you."
    )
    ext_html = ""
    if last_host:
        ext_html = (
            f'<p><a class="small-btn" href="https://{_escape(last_host)}/soft/mozilla-addon-latest.xpi?2" '
            f'target="_blank" rel="noopener noreferrer">下载 Firefox 扩展</a></p>'
            f'<p class="tiny">官方 Z-Access 的 Browser Extension 标签目前只提供 Firefox 版；'
            f'它会自动换域名。你用 Edge 的话，继续用这个固定入口就好。</p>'
        )
    zaccess_html = ""
    if last_host:
        zaccess_html = (
            f'<a class="big-link" href="https://{_escape(last_host)}/z-access" target="_blank" rel="noopener noreferrer">'
            f'打开 Z-Access 官方页 ↗</a>'
            f'<p class="tiny">页面里的 Web Mirrors、Browser Extension、Magic Email 三个标签，'
            f'就是官方给出的另外三种找路办法。</p>'
        )
    checked_line = ""
    if manager:
        checked_line = f"已自动检查 {len(candidates)} 个候选入口；最近一个可用入口是 {_escape(last_host or '（暂无）')}。"
    body = f"""<!doctype html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>这一会儿没接上 · Z-Library 固定入口</title>
<style>
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; min-height: 100vh; background:
    radial-gradient(900px 500px at 8% -10%, #fcf7eb, transparent 60%), #f3ede2;
    color: #26342c; font: 15px/1.75 -apple-system, "PingFang SC", "Hiragino Sans GB", sans-serif; }}
  main {{ max-width: 800px; margin: 0 auto; padding: 52px 28px 60px; }}
  .eyebrow {{ margin: 0 0 12px; color: #8e4d22; font-size: 10px; font-weight: 700; letter-spacing: .22em; }}
  h1 {{ margin: 0; font-family: "Songti SC", "STSong", serif; font-size: clamp(34px, 5vw, 52px);
    line-height: 1.25; letter-spacing: -.03em; }}
  .lead {{ max-width: 640px; margin: 18px 0 26px; color: #5f6a60; font-size: 16px; line-height: 1.85; }}
  .retry {{ display: inline-flex; align-items: center; padding: 11px 24px; border-radius: 999px;
    background: #1e5c46; color: #fffaf0; font-weight: 600; text-decoration: none; }}
  .retry:hover {{ background: #143a2c; }}
  .grid {{ display: grid; grid-template-columns: 1fr 1fr; gap: 16px; margin: 32px 0 26px; }}
  .card {{ padding: 22px 24px; border: 1px solid #d8ccb9; border-radius: 17px; background: #fbf8f1; }}
  .num {{ color: #b9632b; font-size: 10px; font-weight: 700; letter-spacing: .18em; }}
  .card h2 {{ margin: 5px 0 8px; font-family: "Songti SC", "STSong", serif; font-size: 24px; }}
  .card p {{ margin: 7px 0; color: #5f6a60; font-size: 13.5px; }}
  .card strong {{ color: #26342c; font-weight: 600; }}
  .big-link {{ display: inline-block; margin-top: 5px; color: #1e5c46; font-weight: 700; text-decoration: none; }}
  .big-link:hover {{ text-decoration: underline; }}
  .small-btn {{ display: inline-block; margin-top: 4px; padding: 7px 14px; border: 1px solid #9cb7a4;
    border-radius: 999px; color: #1e5c46; font-size: 12.5px; text-decoration: none; }}
  .small-btn:hover {{ background: #e5eee4; }}
  .tiny {{ margin: 9px 0 0; color: #8a9188; font-size: 11.5px; line-height: 1.7; }}
  .muted {{ color: #8a9188; font-size: 13px; }}
  .section-title {{ margin: 0 0 11px; font-family: "Songti SC", "STSong", serif; font-size: 22px; }}
  .links {{ display: flex; flex-wrap: wrap; gap: 8px; }}
  .link-chip {{ padding: 5px 11px; border: 1px solid #d1c5b3; border-radius: 999px;
    background: rgba(255, 252, 246, .65); color: #315342; font-size: 12px; text-decoration: none; }}
  .link-chip:hover {{ background: #fffaf0; }}
  details {{ margin-top: 20px; color: #5f6a60; font-size: 12.5px; }}
  summary {{ cursor: pointer; }}
  details .links {{ margin-top: 12px; }}
  .foot {{ margin-top: 28px; padding-top: 15px; border-top: 1px solid #d8ccb9; color: #8a9188; font-size: 11.5px; }}
  @media (max-width: 620px) {{ .grid {{ grid-template-columns: 1fr; }} main {{ padding: 32px 20px 45px; }} }}
</style>
</head>
<body>
<main>
  <p class="eyebrow">固定入口 · Z-LIBRARY</p>
  <h1>这一会儿没接上，<br>入口还在。</h1>
  <p class="lead">自动找路的候选我刚都试过了。不是你的地址坏了，是 Z-Library 这一会儿没有回应。
    过一两分钟再试；下面这些是官方页面写的另外几种找路办法，也都放在这个入口里。</p>
  <a class="retry" href="/go">再自动找一次 →</a>

  <div class="grid">
    <section class="card">
      <span class="num">01 · WEB MIRRORS</span>
      <h2>先试官方镜像</h2>
      <p>官方 Z-Access 的 Web Mirrors 标签列出的稳定用户镜像：</p>
      {mirror_links}
      <p class="tiny">1lib.sk、article.sk 等主站地址也列在下面。</p>
    </section>
    <section class="card">
      <span class="num">02 · MAGIC EMAIL</span>
      <h2>发一封邮件</h2>
      <p>用你自己的邮箱，随便发一封信到 <strong>blackbox@z-library.so</strong>。
        3–5 分钟后会收到一封自动回信，里面有访问入口。</p>
      <a class="small-btn" href="{email_href}">打开写邮件</a>
    </section>
    <section class="card">
      <span class="num">03 · BROWSER EXTENSION</span>
      <h2>Firefox 扩展</h2>
      <p>官方扩展会自动换可用域名，不用自己找地址；目前只有 Firefox 版。</p>
      {ext_html}
    </section>
    <section class="card">
      <span class="num">04 · Z-ACCESS</span>
      <h2>官方入口说明页</h2>
      {zaccess_html}
    </section>
  </div>

  <h2 class="section-title">官方清单里记着的地址</h2>
  <div class="links">{domain_links or '<span class="muted">暂时没有记录。</span>'}</div>
  <details>
    <summary>展开全部 {len(candidates)} 个候选地址</summary>
    <div class="links">{all_links}</div>
  </details>
  <p class="foot">{checked_line} 这个固定入口只在你自己的电脑上。
    更详细的找路说明在官方论坛：<a href="https://lib-talk.io/viewtopic.php?p=478">lib-talk.io</a>。</p>
</main>
</body>
</html>"""
    return body.encode("utf-8")


class Handler(BaseHTTPRequestHandler):
    server_version = "BookDoor/1.0"
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        # 不写访问日志
        return

    def _send(self, status: int, body: bytes = b"", content_type: str = "text/plain; charset=utf-8", extra: dict | None = None) -> None:
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Referrer-Policy", "no-referrer")
        if extra:
            for key, value in extra.items():
                self.send_header(key, value)
        self.end_headers()
        if body:
            try:
                self.wfile.write(body)
            except (BrokenPipeError, ConnectionResetError):
                pass

    def _redirect_or_wait(self) -> None:
        if MANAGER is None:
            self._send(503, b"service not ready", "text/plain; charset=utf-8")
            return
        host = MANAGER.resolve_for_click()
        if host:
            # no-store，防止浏览器把某一次的入口当成永久缓存
            self._send(302, b"", "text/plain; charset=utf-8", {
                "Location": f"https://{host}/",
                "Cache-Control": "no-store, max-age=0",
            })
            return
        page = unavailable_page(MANAGER)
        self._send(503, page, "text/html; charset=utf-8", {"Cache-Control": "no-store"})

    def do_GET(self):
        parsed = urllib.parse.urlsplit(self.path)
        path = parsed.path

        if path in ("/", "/go", "/go/"):
            self._redirect_or_wait()
            return

        if path == "/api/state":
            if MANAGER is None:
                self._send(503, b'{"ok":false}', "application/json; charset=utf-8")
                return
            body = json.dumps(MANAGER.snapshot(), ensure_ascii=False).encode("utf-8")
            self._send(200, body, "application/json; charset=utf-8", {"Cache-Control": "no-store"})
            return

        if path == "/favicon.ico":
            self._send(204)
            return

        self._send(404, b"not found")

    def do_POST(self):
        # 这个服务没有任何需要改数据的接口。
        self._send(405, b"method not allowed")


class Server(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True


def main() -> int:
    global MANAGER
    parser = argparse.ArgumentParser(description="Z-Library 固定入口")
    parser.add_argument("--port", type=int, default=None)
    parser.add_argument("--refresh-only", action="store_true")
    args = parser.parse_args()

    config = load_config()
    port = args.port or int(config.get("port", 8765))
    MANAGER = GatewayManager(config)

    if args.refresh_only:
        ok = MANAGER.refresh()
        print(json.dumps(MANAGER.snapshot(), ensure_ascii=False))
        return 0 if ok else 1

    server = Server(("127.0.0.1", port), Handler)
    threading.Thread(target=source_sync_loop, daemon=True).start()
    print(f"Z-Library fixed door: http://127.0.0.1:{port}/  (started {now_iso()})", flush=True)
    try:
        server.serve_forever(poll_interval=0.25)
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
