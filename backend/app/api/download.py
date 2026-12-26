"""批量下载任务：一次一个任务，后台线程顺序下载，前端轮询进度。"""
from __future__ import annotations

import logging
import re
import secrets
import threading
import time

from fastapi import APIRouter, Depends, HTTPException

from ..db import connect
from ..schemas import DownloadPayload
from ..services import zlib_client
from .deps import require_session

router = APIRouter(prefix="/api/download", tags=["download"],
                   dependencies=[Depends(require_session)])

log = logging.getLogger(__name__)

MAX_TITLES = 10
MAX_JOBS = 20

_jobs: dict[str, dict] = {}
_current: str | None = None
_lock = threading.Lock()


def _trim_locked() -> None:
    for job_id in list(_jobs):
        if len(_jobs) <= MAX_JOBS:
            break
        if job_id == _current:
            continue
        del _jobs[job_id]


ANTI_BOT_ERROR = re.compile(r"异常页面|反爬|跳转", re.I)
TRANSIENT_ERROR = re.compile(
    r"Timeout|timed out|ERR_|net::|Target closed|browser has been closed|超时|断开|导航|0 条结果",
    re.I,
)


def _try_download(client, title: str, prefer: str) -> dict:
    try:
        result = client.download_best(title, prefer=prefer)
    except Exception as exc:  # noqa: BLE001 - 单本失败不影响整批
        result = {"ok": False, "title": title, "error": f"{type(exc).__name__}: {exc}"}
    if not isinstance(result, dict):
        result = {"ok": False, "title": title, "error": "下载器返回异常"}
    result["requested_title"] = title
    return result


def _regenerate_after_downloads() -> None:
    """下载成功后自动重算今日书单：刚下载的书立即从推荐里剔除。"""
    try:
        from ..services import recommender

        recommender.generate()
    except Exception:  # noqa: BLE001 - 重算失败不影响下载结果
        log.exception("下载完成后重算今日书单失败")


def _run(job_id: str, titles: list[str], prefer: str) -> None:
    global _current
    client = zlib_client.get_client()
    ok_count = 0
    try:
        for title in titles:
            # 结果里的 title 是 Z-Library 实际书名（常与请求书名不同），必须带上
            # requested_title 让前端按请求书名对齐。
            result = _try_download(client, title, prefer)
            err = str(result.get("error") or "")
            if not result.get("ok") and ANTI_BOT_ERROR.search(err):
                # Z-Library 把失效/被风控的会话跳到异常域名：清 cookie 强制重新登录，
                # 然后用新会话重试这一本；否则后续每一本都会撞同一个反爬跳转。
                log.warning("下载《%s》遇到反爬跳转，正在重新登录 Z-Library", title)
                try:
                    client.relogin()
                    result = _try_download(client, title, prefer)
                    result["relogged_in"] = True
                except Exception as exc:  # noqa: BLE001
                    result["relogin_error"] = f"{type(exc).__name__}: {exc}"
                err = str(result.get("error") or "")
            if not result.get("ok") and TRANSIENT_ERROR.search(err):
                time.sleep(1.5)
                retry = _try_download(client, title, prefer)
                retry["retried"] = True
                result = retry
            if result.get("ok"):
                ok_count += 1
                try:
                    from .zlib import note_quota_used

                    note_quota_used(1)
                except Exception:
                    pass
            with _lock:
                job = _jobs.get(job_id)
                if job is None:
                    return
                job["results"].append(result)
                job["finished"] = len(job["results"])
            _record(result, job_id)
        # 先重算书单再标 done，保证前端收到 done 后重新拉取时已不含刚下载的书
        if ok_count > 0:
            _regenerate_after_downloads()
        with _lock:
            job = _jobs.get(job_id)
            if job is not None:
                job["state"] = "done"
    except Exception as exc:  # noqa: BLE001
        with _lock:
            job = _jobs.get(job_id)
            if job is not None:
                job["state"] = "failed"
                job["error"] = f"{type(exc).__name__}: {exc}"
    finally:
        with _lock:
            if _current == job_id:
                _current = None


def _record(result: dict, job_id: str) -> None:
    try:
        with connect() as conn:
            conn.execute(
                "INSERT INTO downloads(job_id, title, ok, file, ext, rating, size, error, "
                "created_at) VALUES(?,?,?,?,?,?,?,?,?)",
                (job_id, result.get("title") or "", 1 if result.get("ok") else 0,
                 result.get("file") or "", result.get("ext") or "",
                 float(result.get("rating") or 0), int(result.get("size") or 0),
                 result.get("error") or "", time.time()),
            )
    except Exception:  # noqa: BLE001 - 记录失败不该让下载失败，但必须留下日志
        log.exception("下载历史写入失败：%s", result.get("title") or "")


def create_download_job(titles: list[str]) -> dict:
    """创建下载任务：校验额度、建 job、起后台线程，返回 `{ok, job_id, total, remaining}`。

    `/api/download` 和书库的 `/api/catalog/download` 共用这一套逻辑，
    保证一次只允许一个任务、并发控制不重复实现。
    """
    global _current
    from .. import config

    titles = [t.strip() for t in titles if t and t.strip()]
    if not titles:
        raise HTTPException(400, "没有有效的书名")
    if len(titles) > MAX_TITLES:
        raise HTTPException(400, f"一次最多下载 {MAX_TITLES} 本，本次给了 {len(titles)} 本")

    # 先在锁外快速挡掉「已有任务」，避免在忙时还去读额度（读额度要起浏览器）
    with _lock:
        if _current is not None:
            raise HTTPException(409, "已有下载任务在进行中，请等它结束")

    # 一次只允许一个任务：额度读取 -> 校验 -> 创建任务整段都持有 _lock，
    # 否则两个并发请求可能都读到同一个 remaining 并各自建任务（TOCTOU）。
    with _lock:
        if _current is not None:
            raise HTTPException(409, "已有下载任务在进行中，请等它结束")
        # 不在提交请求里开浏览器实时读额度：Z-Library 的浏览器校验可能要几十秒
        # 甚至几分钟，旧实现会让按钮一直卡在「正在提交 N 本…」。
        # 用页面已经拿到的额度缓存做快速校验；实际下载时站点仍会按真实额度放行/拒绝。
        from .zlib import cached_quota

        quota = cached_quota()
        remaining: int | None = None
        if quota.get("ok") and quota.get("remaining") is not None:
            remaining = int(quota.get("remaining") or 0)
            if remaining < len(titles):
                raise HTTPException(409, f"剩余下载额度不足：剩余 {remaining}，本次要下 {len(titles)}")
        job_id = secrets.token_hex(8)
        _jobs[job_id] = {"state": "running", "total": len(titles), "finished": 0,
                         "results": [], "error": "", "created_at": time.time()}
        _current = job_id
        _trim_locked()

    priority = config.load_settings().get("format_priority") or []
    prefer = str(priority[0]) if priority else "epub"
    threading.Thread(target=_run, args=(job_id, titles, prefer),
                     name=f"download-{job_id}", daemon=True).start()
    payload: dict = {"ok": True, "job_id": job_id, "total": len(titles)}
    if remaining is not None:
        payload["remaining"] = remaining
    return payload


@router.post("")
def start_download(payload: DownloadPayload) -> dict:
    """开始批量下载任务（书库「直接下载」复用同一个入口）。"""
    return create_download_job(payload.titles)


@router.get("/history")
def history(limit: int = 50) -> dict:
    limit = max(1, min(limit, 200))
    with connect() as conn:
        rows = [dict(r) for r in conn.execute(
            "SELECT title, ok, file, ext, rating, size, error, created_at "
            "FROM downloads ORDER BY id DESC LIMIT ?", (limit,)).fetchall()]
    for row in rows:
        row["ok"] = bool(row["ok"])
    return {"ok": True, "items": rows}


@router.get("/{job_id}")
def job_status(job_id: str) -> dict:
    with _lock:
        job = _jobs.get(job_id)
        if job is None:
            raise HTTPException(404, "未知任务")
        payload = {
            "ok": True, "job_id": job_id, "state": job["state"],
            "total": job["total"], "finished": job["finished"],
            "results": list(job["results"]), "error": job["error"],
        }
    return payload
