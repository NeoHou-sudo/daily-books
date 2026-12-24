"""管理密码与会话。"""
from __future__ import annotations

import threading

from fastapi import APIRouter, Cookie, HTTPException, Request, Response

from .. import security
from ..db import get_setting, set_setting
from ..schemas import LoginPayload, SetupPayload
from .deps import COOKIE_NAME, session_valid

router = APIRouter(prefix="/api/auth", tags=["auth"])

# 初始化期间串行化：检查「是否已初始化」与写入密码必须是一个原子动作，
# 否则两个并发请求都能通过检查（TOCTOU），局域网里谁先到谁拿到后台。
_setup_lock = threading.Lock()
_LOCAL_HOSTS = {"127.0.0.1", "::1", "localhost"}

_COOKIE_MAX_AGE = 7 * 86400


def _issue(response: Response) -> None:
    secret = security.ensure_bootstrap_secret()
    token = security.new_token()
    value = security.sign_session(token, secret, _COOKIE_MAX_AGE)
    response.set_cookie(
        COOKIE_NAME, value,
        max_age=_COOKIE_MAX_AGE, httponly=True, samesite="lax", path="/",
    )


@router.get("/status")
def auth_status(db_session: str | None = Cookie(default=None)) -> dict:
    initialised = bool(get_setting("admin_password_hash", ""))
    return {"ok": True, "initialised": initialised, "logged_in": session_valid(db_session)}


@router.post("/setup")
def setup(payload: SetupPayload, request: Request, response: Response) -> dict:
    # 只允许本机完成首次初始化：服务可能监听 0.0.0.0 给手机用，
    # 那样同网段任何人（或穿透后的任何人）都能抢在主人之前设密码接管后台。
    client = (request.client.host if request.client else "") or ""
    if client not in _LOCAL_HOSTS:
        raise HTTPException(
            403,
            "只能在运行服务的本机上完成首次初始化。请在电脑上打开 http://127.0.0.1:8000/admin 设置密码。",
        )
    if len(payload.password) < 6:
        raise HTTPException(400, "密码至少 6 位")
    with _setup_lock:
        if get_setting("admin_password_hash", ""):
            raise HTTPException(409, "后台已经初始化过了，请直接登录")
        set_setting("admin_password_hash", security.hash_password(payload.password))
    _issue(response)
    return {"ok": True}


@router.post("/login")
def login(payload: LoginPayload, response: Response) -> dict:
    stored = get_setting("admin_password_hash", "")
    if not stored:
        raise HTTPException(409, "还没设置管理密码，请先完成初始化")
    if not security.verify_password(payload.password, stored):
        raise HTTPException(401, "密码不正确")
    _issue(response)
    return {"ok": True}


@router.post("/logout")
def logout(response: Response) -> dict:
    response.delete_cookie(COOKIE_NAME, path="/")
    return {"ok": True}


@router.get("/me")
def me(db_session: str | None = Cookie(default=None)) -> dict:
    return {"ok": True, "logged_in": session_valid(db_session)}
