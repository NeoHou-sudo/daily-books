"""管理密码与会话。"""
from __future__ import annotations

from fastapi import APIRouter, Cookie, Depends, HTTPException, Response

from .. import config, security
from ..db import get_setting, set_setting
from ..schemas import LoginPayload, SetupPayload
from .deps import COOKIE_NAME, session_valid

router = APIRouter(prefix="/api/auth", tags=["auth"])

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
def setup(payload: SetupPayload, response: Response) -> dict:
    if get_setting("admin_password_hash", ""):
        raise HTTPException(409, "后台已经初始化过了，请直接登录")
    if len(payload.password) < 6:
        raise HTTPException(400, "密码至少 6 位")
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
