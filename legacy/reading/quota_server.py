#!/usr/bin/env python3
"""本机额度服务（只监听 127.0.0.1:8766）。

GET /quota  -> 实时登录 Z-Library 读取今日下载额度，返回 JSON：
              {ok, used, limit, remaining, reset_text, checked_at}
GET /       -> 书单 latest.html（也支持经 http://127.0.0.1:8766/ 打开）
GET /latest.html -> 同上
GET /favicon.ico -> 204

POST /download -> 按书名数组在后台顺序下载（每次最多 10 本）：
              请求 {"titles": ["书名1", "书名2", ...]}
              成功 200 {ok, job_id, total, remaining}
              剩余额度不足 409 {ok, error, remaining}（不创建任务）
              已有任务在跑 409 {ok, error}（不创建任务）
GET /download/status?job_id=... -> 后台任务进度，返回 JSON：
              {ok, job_id, state, total, finished, results, error}
              state 是 running/done/failed，results 按完成顺序追加每本书的结果；
              未知 job_id 返回 404 {ok, error}。完成的任务留在内存里（最多 20 个）。

书单 HTML 用 JS 打开时调用 /quota，只显示 remaining 数量的推荐；下载按钮 POST
/download，然后轮询 /download/status 看进度。服务是多线程的（ThreadingHTTPServer），
所以一个下载任务不会阻塞 /quota。

Playwright 同步对象只能在创建它的线程里用：额度读取固定放在一条独立的额度线程里
串行执行（模块级 _quota_lock 同时保护 5 秒缓存和 QuotaReader 的首次创建），每个
下载任务用自己的线程和一个 BookDownloader（复用一次登录，结束时 close()）。

用带 Playwright 的 anaconda python 运行（由 LaunchAgent com.neo.dailybooks.quota 守护）。
"""
from __future__ import annotations

import json
import queue
import secrets
import threading
import time
from datetime import datetime
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

import downloader
import quota

BASE_DIR = Path(__file__).resolve().parent
OUT_DIR = BASE_DIR / "out"
HOST, PORT = "127.0.0.1", 8766
CACHE_TTL = 5.0  # 秒；避免同一瞬间多个请求重复登录，但重新打开能很快拿到新值
MAX_TITLES = 10  # 一次下载最多几本
MAX_JOBS = 20  # 内存里最多留几个任务记录（完成的任务仍可继续轮询）
MAX_BODY = 64 * 1024  # POST /download 请求体上限（字节）

# 额度：_quota_lock 串行化所有额度访问，QuotaReader 第一次用时在锁里创建。
# Playwright 同步对象只能在创建它的线程里用，所以真正的读额度动作固定跑在
# 一条独立的额度线程（_quota_worker）里；锁保证同一时刻只有一次读在跑。
_cache: dict = {"at": 0.0, "data": None}
_reader: quota.QuotaReader | None = None
_quota_lock = threading.Lock()
_quota_queue: queue.Queue = queue.Queue()
_quota_thread: threading.Thread | None = None

# 下载任务：_jobs_lock 保护 _jobs 和 _current_job（同一时刻只允许一个任务在跑）。
_jobs: dict[str, dict] = {}
_jobs_lock = threading.Lock()
_current_job: str | None = None


def _log(message: str) -> None:
    print(time.strftime("%Y-%m-%d %H:%M:%S"), message, flush=True)


def _now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _read_quota() -> dict:
    """只能在额度线程里调用；第一次用时才创建 QuotaReader。"""
    global _reader
    if _reader is None:
        _reader = quota.QuotaReader()
    return _reader.read()


def _quota_worker() -> None:
    """额度线程：固定一条线程持有 Playwright 会话，保证同步 API 不被跨线程使用。"""
    while True:
        reply: queue.Queue = _quota_queue.get()
        try:
            reply.put(_read_quota())
        except Exception as exc:  # 兜底：额度线程不能因为一次异常就退出
            reply.put({"ok": False, "error": f"{type(exc).__name__}: {str(exc)[:200]}",
                       "checked_at": _now_iso()})


def get_quota() -> dict:
    with _quota_lock:
        now = time.monotonic()
        cached = _cache.get("data")
        if cached and now - _cache.get("at", 0.0) < CACHE_TTL:
            return cached
        global _quota_thread
        if _quota_thread is None or not _quota_thread.is_alive():
            _quota_thread = threading.Thread(target=_quota_worker, name="quota", daemon=True)
            _quota_thread.start()
        reply: queue.Queue = queue.Queue(maxsize=1)
        _quota_queue.put(reply)
        data = reply.get()
        if data.get("ok"):
            _cache.update(at=now, data=data)
        return data


def _validate_titles(titles: object) -> str:
    """校验 POST /download 的 titles；合法返回空串，否则返回中文错误说明。"""
    if not isinstance(titles, list) or not titles:
        return "titles 必须是非空的书名数组"
    if len(titles) > MAX_TITLES:
        return f"一次最多下载 {MAX_TITLES} 本，本次给了 {len(titles)} 本"
    for index, title in enumerate(titles, 1):
        if not isinstance(title, str) or not title.strip():
            return f"第 {index} 个书名不是有效的非空字符串"
    return ""


def _trim_jobs_locked() -> None:
    """只保留最近 MAX_JOBS 个任务记录；正在跑的任务不删。调用者需持有 _jobs_lock。"""
    for job_id in list(_jobs):
        if len(_jobs) <= MAX_JOBS:
            break
        if job_id == _current_job:
            continue
        del _jobs[job_id]


def _job_payload(job_id: str, job: dict) -> dict:
    """GET /download/status 的 JSON；调用者需持有 _jobs_lock（results 在这里拷贝）。"""
    return {
        "ok": True,
        "job_id": job_id,
        "state": job["state"],
        "total": job["total"],
        "finished": job["finished"],
        "results": list(job["results"]),
        "error": job["error"],
    }


def _run_job(job_id: str, titles: list[str]) -> None:
    """后台线程：用同一个 BookDownloader 顺序下载，每本书单独 try/except。"""
    global _current_job
    started = time.monotonic()
    total = len(titles)
    _log(f"[download] 任务 {job_id} 开始：{total} 本")
    dl: downloader.BookDownloader | None = None
    ok_count = 0
    try:
        dl = downloader.BookDownloader()
        for index, title in enumerate(titles, 1):
            try:
                result = dl.download_best(title)
            except Exception as exc:
                result = {"ok": False, "title": title,
                          "error": f"{type(exc).__name__}: {str(exc)[:200]}"}
            if result.get("ok"):
                ok_count += 1
                _log(f"[download] 任务 {job_id} 第 {index}/{total} 本完成："
                     f"《{result.get('title')}》-> {result.get('file')}")
            else:
                _log(f"[download] 任务 {job_id} 第 {index}/{total} 本失败："
                     f"《{title}》{result.get('error')}")
            with _jobs_lock:
                job = _jobs.get(job_id)
                if job is None:  # 记录已被裁剪：停止，不再继续消耗额度
                    return
                job["results"].append(result)
                job["finished"] = len(job["results"])
        with _jobs_lock:
            job = _jobs.get(job_id)
            if job is not None:
                job["state"] = "done"
    except Exception as exc:
        with _jobs_lock:
            job = _jobs.get(job_id)
            if job is not None:
                job["state"] = "failed"
                job["error"] = f"{type(exc).__name__}: {str(exc)[:200]}"
        _log(f"[download] 任务 {job_id} 异常：{type(exc).__name__}: {str(exc)[:200]}")
    finally:
        if dl is not None:
            try:
                dl.close()
            except Exception as exc:
                _log(f"[download] 任务 {job_id} 关闭下载器失败：{type(exc).__name__}: {str(exc)[:200]}")
        with _jobs_lock:
            if _current_job == job_id:
                _current_job = None
        elapsed = time.monotonic() - started
        _log(f"[download] 任务 {job_id} 结束：{ok_count}/{total} 本成功，用时 {elapsed:.1f}s")


class Handler(BaseHTTPRequestHandler):
    server_version = "DailyBooksQuota/1.0"

    def _common_headers(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Private-Network", "true")
        self.send_header("Cache-Control", "no-store")

    def _send_json(self, status: int, obj: dict):
        body = json.dumps(obj, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self._common_headers()
        self.end_headers()
        self.wfile.write(body)

    def _send_file(self, path: Path, content_type: str):
        try:
            body = path.read_bytes()
        except OSError:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self._common_headers()
        self.end_headers()
        self.wfile.write(body)

    def _read_json_body(self) -> dict:
        try:
            length = int(self.headers.get("Content-Length") or 0)
        except (TypeError, ValueError):
            raise ValueError("Content-Length 不合法")
        if length <= 0:
            raise ValueError("请求体为空")
        if length > MAX_BODY:
            raise ValueError("请求体太大")
        raw = self.rfile.read(length)
        try:
            body = json.loads(raw.decode("utf-8"))
        except (UnicodeDecodeError, json.JSONDecodeError):
            raise ValueError("请求体不是合法的 JSON")
        if not isinstance(body, dict):
            raise ValueError("请求体必须是 JSON 对象")
        return body

    def do_OPTIONS(self):
        self.send_response(204)
        self.send_header("Access-Control-Allow-Methods", "GET, POST, OPTIONS")
        self.send_header("Access-Control-Allow-Headers", "*")
        self._common_headers()
        self.end_headers()

    def do_GET(self):
        parsed = urlparse(self.path)
        path = parsed.path
        if path == "/quota":
            self._send_json(200, get_quota())
        elif path == "/download/status":
            job_id = (parse_qs(parsed.query).get("job_id") or [""])[0]
            with _jobs_lock:
                job = _jobs.get(job_id)
                payload = _job_payload(job_id, job) if job is not None else None
            if payload is None:
                self._send_json(404, {"ok": False, "error": "未知任务"})
            else:
                self._send_json(200, payload)
        elif path in ("/", "/index.html", "/latest.html", "/out/latest.html"):
            self._send_file(OUT_DIR / "latest.html", "text/html; charset=utf-8")
        elif path == "/favicon.ico":
            self.send_response(204)
            self.end_headers()
        else:
            self.send_error(404)

    def do_POST(self):
        global _current_job
        parsed = urlparse(self.path)
        if parsed.path != "/download":
            self.send_error(404)
            return
        try:
            body = self._read_json_body()
        except ValueError as exc:
            self._send_json(400, {"ok": False, "error": str(exc)})
            return
        titles = body.get("titles")
        problem = _validate_titles(titles)
        if problem:
            self._send_json(400, {"ok": False, "error": problem})
            return
        clean = [title.strip() for title in titles]
        current = get_quota()
        if not current.get("ok"):
            self._send_json(503, {"ok": False,
                                  "error": f"读取下载额度失败：{current.get('error') or '未知错误'}"})
            return
        remaining = int(current.get("remaining") or 0)
        job_id = ""
        conflict: dict | None = None
        with _jobs_lock:
            if remaining < len(clean):
                conflict = {"ok": False,
                            "error": f"剩余下载额度不足：剩余 {remaining}，本次要下 {len(clean)}",
                            "remaining": remaining}
            elif _current_job is not None:
                conflict = {"ok": False, "error": "已有下载任务在进行中，请等它结束"}
            else:
                job_id = secrets.token_hex(8)
                _jobs[job_id] = {
                    "state": "running", "total": len(clean), "finished": 0,
                    "results": [], "error": "", "created_at": _now_iso(),
                }
                _current_job = job_id
                _trim_jobs_locked()
                threading.Thread(target=_run_job, args=(job_id, clean),
                                 name=f"download-{job_id}", daemon=True).start()
        if conflict is not None:
            self._send_json(409, conflict)
            return
        _log(f"[download] 任务 {job_id} 已创建：{len(clean)} 本，剩余额度 {remaining}")
        self._send_json(200, {"ok": True, "job_id": job_id, "total": len(clean),
                              "remaining": remaining})

    def log_message(self, fmt, *args):
        print(time.strftime("%Y-%m-%d %H:%M:%S"), self.address_string(), fmt % args, flush=True)


def main() -> int:
    # 启动时先登录一次，页面第一次打开就不用等首次登录
    try:
        print("quota warmup:", json.dumps(get_quota(), ensure_ascii=False), flush=True)
    except Exception as exc:
        print("quota warmup failed:", repr(exc), flush=True)
    srv = ThreadingHTTPServer((HOST, PORT), Handler)
    print(f"quota server listening on http://{HOST}:{PORT}/", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        srv.server_close()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
