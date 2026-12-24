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
    """真正读一次额度：先试现成会话，读不到再登录一次。"""
    credentials = _stored_credentials()
    if credentials is None:
        return {**_EMPTY_QUOTA, "ok": False, "error": "还没保存 Z-Library 账号，请先登录"}
    try:
        raw = read_quota()
    except Exception as exc:
        raw = {"ok": False, "error": f"读取额度失败：{_error_text(exc)}"}
    if not (isinstance(raw, dict) and raw.get("ok")):
        # read_quota 用的是独立的额度会话，可能还没登录：用保存的账号登录一次再读
        try:
            ZlibClient(quota_session).login(*credentials)
            raw = read_quota()
        except Exception as exc:
            return {**_EMPTY_QUOTA, "ok": False, "error": f"读取额度失败：{_error_text(exc)}"}
    return _normalise_quota(raw)


def _quota(force: bool = False) -> dict:
    """读额度。`force=False` 时只用内存里的上次结果，避免打开后台就开浏览器。

    显式点「刷新额度」（GET /quota）或刚登录（POST /login）才会真正去读。
    """
    with _quota_lock:
        cached = dict(_quota_cache)
    if not force and cached:
        return dict(cached.get("data") or {**_EMPTY_QUOTA, "ok": False, "error": "尚未读取额度"})
    data = _fetch_quota()
    if _stored_credentials() is not None:  # 未配置账号时不缓存，配好后立刻生效
        with _quota_lock:
            _quota_cache.update(at=time.monotonic(), data=dict(data))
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
        quota = _normalise_quota(client.quota())
    except Exception as exc:
        quota = {**_EMPTY_QUOTA, "ok": False, "error": f"登录成功，但读取额度失败：{_error_text(exc)}"}
    with _quota_lock:
        _quota_cache.update(at=time.monotonic(), data=dict(quota))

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
    with _quota_lock:
        has_cache = bool(_quota_cache)
    payload = _quota(force=refresh or not has_cache)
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
