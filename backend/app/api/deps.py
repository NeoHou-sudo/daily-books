"""认证依赖：会话 Cookie 校验。"""
from __future__ import annotations

from fastapi import Cookie, HTTPException, status

from .. import security

COOKIE_NAME = "db_session"


def require_session(db_session: str | None = Cookie(default=None)) -> None:
    """受保护接口的依赖；未登录抛 401。"""
    secret = security.ensure_bootstrap_secret()
    if not db_session or not security.check_session(db_session, secret):
        raise HTTPException(status_code=status.HTTP_401_UNAUTHORIZED, detail="未登录")


def session_valid(db_session: str | None) -> bool:
    secret = security.ensure_bootstrap_secret()
    return bool(db_session and security.check_session(db_session, secret))
