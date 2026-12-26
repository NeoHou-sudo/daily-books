"""Z-Library 账号与入口接口（形状见 docs/API.md「Z-Library 账号与入口」）。

- 账号密码用 `db.set_secret` 加密保存；密码永远不回传前端。
- 登录验证与额度读取复用 `services/zlib_client.ZlibClient`（Playwright 会话）。
- 入口发现走 `services/zlib_door`（纯标准库探测），结果缓存在 door_state 里。
"""
from __future__ import annotations

import threading
import time
from typing import Any

from fastapi import APIRouter, Depends
from fastapi.responses import JSONResponse

from .. import db
from ..schemas import AddressRefreshPayload, ZlibLoginPayload
from ..services import zlib_door
from ..services.zlib_client import ZlibClient, quota_session, read_quota
from .deps import require_session

router = APIRouter(prefix="/api/zlib", tags=["zlib"], dependencies=[Depends(require_session)])

SECRET_EMAIL = "zlib_email"
SECRET_PASSWORD = "zlib_password"

_EMPTY_QUOTA = {"used": 0, "limit": 0, "remaining": 0, "reset_text": "", "checked_at": ""}

_quota_lock = threading.Lock()
_quota_cache: dict[str, Any] = {}
_QUOTA_CACHE_KEY = "zlib_quota_cache"   # door_state 里的持久化键（重启后仍能秒显上次额度）


# ------------------------------------------------------------------ 小工具


def _fail(status_code: int, message: str, **extra) -> JSONResponse:
    """统一错误形状 `{"ok": false, "error": "<中文说明>"}`（detail 兼容旧前端）。"""
    return JSONResponse(
        {"ok": False, "error": message, "detail": message, **extra},
        status_code=status_code,
    )


def _error_text(exc: BaseException) -> str:
    text = str(exc).strip() or type(exc).__name__
    return text[:200]


def _stored_credentials() -> tuple[str, str] | None:
    """已保存的 Z-Library 账号；缺一个就当没配置。"""
    email = db.get_secret(SECRET_EMAIL) or ""
    password = db.get_secret(SECRET_PASSWORD) or ""
    return (email, password) if email and password else None


def _normalise_quota(raw: Any) -> dict:
    """把 ZlibClient 的额度结果收敛成 `{ok, used, limit, remaining, reset_text, checked_at}`。"""
    payload = {**_EMPTY_QUOTA, "ok": False}
    if not isinstance(raw, dict):
        payload["error"] = "读取今日下载额度失败"
        return payload
    for key in ("used", "limit", "remaining"):
        try:
            payload[key] = int(raw.get(key) or 0)
        except (TypeError, ValueError):
            payload[key] = 0
    if "remaining" not in raw:
        payload["remaining"] = max(0, payload["limit"] - payload["used"])
    payload["reset_text"] = str(raw.get("reset_text") or "")
    payload["checked_at"] = str(raw.get("checked_at") or "")
    payload["ok"] = raw.get("ok") is not False
    if not payload["ok"]:
        payload["error"] = str(raw.get("error") or "读取今日下载额度失败")
    return payload


def _fetch_quota() -> dict:
    """真正读一次额度：用保存的账号确保额度会话已登录（幂等），再读下载页。

    先 login 而不是先读：额度会话没登录时直接开下载页会先卡在校验/跳转上，
    白等一轮才回退到登录；`_login_with` 本身会处理 Z-Library 的浏览器检查
    并验证下载页可用，已有会话时直接通过。
    """
    credentials = _stored_credentials()
    if credentials is None:
        return {**_EMPTY_QUOTA, "ok": False, "error": "还没保存 Z-Library 账号，请先登录"}
    try:
        info = ZlibClient(quota_session).login(*credentials)
        # login 在下载页校验会话时已读到额度，直接复用，省一次页面导航
        raw = info.get("quota") if isinstance(info, dict) else None
        if not isinstance(raw, dict) or not raw.get("ok"):
            raw = read_quota()
    except Exception as exc:
        return {**_EMPTY_QUOTA, "ok": False, "error": f"读取额度失败：{_error_text(exc)}"}
    return _normalise_quota(raw)


def cached_quota() -> dict:
    """只读缓存额度（内存或持久化 door_state），绝不开浏览器。"""
    global _quota_cache
    with _quota_lock:
        cached = dict(_quota_cache).get("data")
    if isinstance(cached, dict) and cached.get("ok"):
        return dict(cached)
    try:
        persisted = db.get_door_state(_QUOTA_CACHE_KEY, None)
    except Exception:
        persisted = None
    if isinstance(persisted, dict) and persisted.get("ok"):
        with _quota_lock:
            if not _quota_cache.get("data"):
                _quota_cache.update(at=0.0, data=dict(persisted))
        return dict(persisted)
    return {}


def note_quota_used(count: int = 1) -> None:
    """一次下载成功后本地扣减缓存额度，避免页面继续显示旧剩余数。"""
    if count <= 0:
        return
    with _quota_lock:
        cached = _quota_cache.get("data")
        if not (isinstance(cached, dict) and cached.get("ok")):
            return
        updated = dict(cached)
        limit = int(updated.get("limit") or 0)
        used = min(limit, int(updated.get("used") or 0) + count) if limit > 0 else int(updated.get("used") or 0) + count
        updated["used"] = used
        updated["remaining"] = max(0, limit - used) if limit > 0 else max(0, int(updated.get("remaining") or 0) - count)
        updated["checked_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
        _quota_cache.update(at=time.monotonic(), data=updated)
    _save_quota_cache(updated)


def _save_quota_cache(data: dict) -> None:
    """把成功的额度结果写进 door_state，服务重启后页面先显示上次结果。"""
    try:
        if isinstance(data, dict) and data.get("ok"):
            db.set_door_state(_QUOTA_CACHE_KEY, dict(data))
    except Exception:
        pass


def _quota(force: bool = False) -> dict:
    """读额度。`force=False` 时只用缓存，避免打开后台就开浏览器。

    缓存先看内存，内存为空时从 door_state 恢复（服务重启后页面秒显上次额度，
    不会一直卡在「正在读取额度…」）。显式刷新 `?refresh=1` 或刚登录才会真读。
    """
    with _quota_lock:
        cached = dict(_quota_cache)
    if not force and not cached:
        try:
            persisted = db.get_door_state(_QUOTA_CACHE_KEY, None)
        except Exception:
            persisted = None
        if isinstance(persisted, dict) and persisted.get("ok"):
            cached = {"at": 0.0, "data": persisted}
            with _quota_lock:
                _quota_cache.update(cached)
    if not force and cached:
        return dict(cached.get("data") or {**_EMPTY_QUOTA, "ok": False, "error": "尚未读取额度"})
    data = _fetch_quota()
    if _stored_credentials() is not None:  # 未配置账号时不缓存，配好后立刻生效
        with _quota_lock:
            _quota_cache.update(at=time.monotonic(), data=dict(data))
        if data.get("ok"):
            _save_quota_cache(data)
    return data


# ------------------------------------------------------------------ 接口


@router.get("/status")
def zlib_status() -> dict:
    """账号与入口概况；密码不回传，只回邮箱明文方便确认。"""
    credentials = _stored_credentials()
    entry = zlib_door.cached_entry()
    return {
        "ok": True,
        "configured": credentials is not None,
        "email": credentials[0] if credentials else "",
        "address": entry["address"],
        "address_source": entry["source"],
        "quota": _quota(force=False),
    }


@router.post("/login")
def zlib_login(payload: ZlibLoginPayload) -> dict:
    """登录 Z-Library 验证账号，成功后加密保存并返回额度。"""
    email = payload.email.strip()
    client = ZlibClient()
    try:
        result = client.login(email, payload.password) or {}
    except Exception as exc:
        return _fail(400, f"登录 Z-Library 失败：{_error_text(exc)}")

    # ZlibClient 内部也会写这两个密钥；这里再写一遍，保证两者一定成对落库
    db.set_secret(SECRET_EMAIL, email)
    db.set_secret(SECRET_PASSWORD, payload.password)

    try:
        quota = _normalise_quota(result.get("quota") if isinstance(result, dict) else None)
        if not quota.get("ok"):
            quota = _normalise_quota(client.quota())
    except Exception as exc:
        quota = {**_EMPTY_QUOTA, "ok": False, "error": f"登录成功，但读取额度失败：{_error_text(exc)}"}
    with _quota_lock:
        _quota_cache.update(at=time.monotonic(), data=dict(quota))
    if quota.get("ok"):
        _save_quota_cache(quota)

    address = str(result.get("address") or "").strip() or zlib_door.cached_entry()["address"]
    return {"ok": True, "email": email, "address": address, "quota": quota}


@router.delete("/login")
def zlib_logout() -> dict:
    """清除已保存的 Z-Library 账号（不返回任何账号信息）。"""
    try:
        ZlibClient().logout()  # 顺带丢掉已登录的浏览器会话
    except Exception:
        pass
    db.delete_secret(SECRET_EMAIL)
    db.delete_secret(SECRET_PASSWORD)
    with _quota_lock:
        _quota_cache.clear()
    return {"ok": True}


@router.get("/quota")
def zlib_quota(refresh: bool = False) -> dict:
    """今日下载额度；未配置账号或读不到时 `ok=False` 并带中文原因。

    默认读内存缓存：真读额度要起浏览器，Z-Library 上实测要 38 秒，
    每次打开后台都等这么久是不可接受的。`?refresh=1` 才强制真读。
    首次（进程刚起、缓存为空）且已配置账号时，才真读一次。
    """
    # 不在 handler 里判断 has_cache：_quota() 自己会从 door_state 恢复持久化缓存，
    # 进程重启后也能秒回上次额度；只有显式 refresh=1 才真正去开浏览器。
    payload = _quota(force=bool(refresh))
    if not payload.get("ok"):
        message = str(payload.get("error") or "读取今日下载额度失败")
        return JSONResponse(
            {**payload, "ok": False, "error": message, "detail": message}, status_code=400
        )
    return payload


@router.post("/address/refresh")
def zlib_address_refresh(payload: AddressRefreshPayload | None = None) -> dict:
    """重新探测 Z-Library 入口（`auto | eapi | mirror | mail`）。"""
    method = payload.method if payload is not None else "auto"
    result = zlib_door.discover(method)
    if not result.get("address"):
        return _fail(
            503,
            "所有候选入口都没有响应，请稍后再试",
            address="",
            source="",
            candidates=result.get("candidates", []),
        )
    return {
        "ok": True,
        "address": result["address"],
        "source": result["source"],
        "candidates": result["candidates"],
    }
