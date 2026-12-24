"""邮箱账号管理、SMTP/IMAP 连通性测试与 Magic Email 取入口。

- 邮箱密码加密存在 `mail_accounts.password_enc`，列表接口只回 `has_password`。
- `POST /accounts` 用邮箱地址判重：已存在就更新，`password` 空串表示保留原密码。
- `/test` 真实连一次 SMTP 与 IMAP 登录；`/magic` 发信并轮询回信（超时转 504）。
"""
from __future__ import annotations

import time
from typing import Any

from fastapi import APIRouter, Depends
from fastapi.responses import JSONResponse

from .. import security
from ..db import connect
from ..schemas import MagicMailPayload, MailAccountPayload, MailTestPayload
from ..services import magic_email
from .deps import require_session

router = APIRouter(prefix="/api/mail", tags=["mail"], dependencies=[Depends(require_session)])

_COLUMNS = (
    "id, name, email, smtp_host, smtp_port, imap_host, imap_port, use_ssl, password_enc"
)


# ------------------------------------------------------------------ 小工具


def _fail(status_code: int, message: str, **extra) -> JSONResponse:
    """统一错误形状 `{"ok": false, "error": "<中文说明>"}`（detail 兼容旧前端）。"""
    return JSONResponse(
        {"ok": False, "error": message, "detail": message, **extra},
        status_code=status_code,
    )


def _public(row: dict) -> dict:
    """给前端看的账号信息：密码只回一个布尔值。"""
    return {
        "id": row["id"],
        "name": row["name"],
        "email": row["email"],
        "smtp_host": row["smtp_host"],
        "smtp_port": row["smtp_port"],
        "imap_host": row["imap_host"],
        "imap_port": row["imap_port"],
        "has_password": bool(row["password_enc"]),
    }


def _row(account_id: int) -> dict | None:
    with connect() as conn:
        row = conn.execute(
            f"SELECT {_COLUMNS} FROM mail_accounts WHERE id = ?", (account_id,)
        ).fetchone()
    return dict(row) if row else None


def _account_for_network(row: dict) -> dict:
    """补上解密后的密码，给 magic_email 用（只在内存里传递，不落日志）。"""
    account = dict(row)
    account["use_ssl"] = bool(row.get("use_ssl"))
    account["password"] = security.decrypt(bytes(row["password_enc"])) if row.get("password_enc") else ""
    account.pop("password_enc", None)
    return account


# ------------------------------------------------------------------ 账号


@router.get("/accounts")
def list_accounts() -> list[dict]:
    """全部邮箱账号（按创建时间排序，不含密码）。"""
    with connect() as conn:
        rows = [
            dict(row)
            for row in conn.execute(
                f"SELECT {_COLUMNS} FROM mail_accounts ORDER BY id"
            ).fetchall()
        ]
    return [_public(row) for row in rows]


@router.post("/accounts")
def save_account(payload: MailAccountPayload) -> Any:
    """新增或更新邮箱账号（按邮箱地址判重）；`password` 空串表示保留原密码。"""
    email_addr = payload.email.strip()
    name = payload.name.strip()
    smtp_host = payload.smtp_host.strip()
    imap_host = payload.imap_host.strip()
    use_ssl = 1 if payload.use_ssl else 0
    password = payload.password
    with connect() as conn:
        existing = conn.execute(
            "SELECT id, password_enc FROM mail_accounts WHERE lower(email) = lower(?) "
            "ORDER BY id LIMIT 1",
            (email_addr,),
        ).fetchone()
        if existing is None:
            if not password:
                return _fail(400, "新建邮箱账号要填写密码或授权码")
            cursor = conn.execute(
                "INSERT INTO mail_accounts(name, email, smtp_host, smtp_port, imap_host, "
                "imap_port, use_ssl, password_enc, created_at) VALUES(?,?,?,?,?,?,?,?,?)",
                (name, email_addr, smtp_host, payload.smtp_port, imap_host,
                 payload.imap_port, use_ssl, security.encrypt(password), time.time()),
            )
            return {"ok": True, "id": int(cursor.lastrowid)}
        account_id = int(existing["id"])
        conn.execute(
            "UPDATE mail_accounts SET name = ?, smtp_host = ?, smtp_port = ?, imap_host = ?, "
            "imap_port = ?, use_ssl = ? WHERE id = ?",
            (name, smtp_host, payload.smtp_port, imap_host, payload.imap_port, use_ssl, account_id),
        )
        if password:
            conn.execute(
                "UPDATE mail_accounts SET password_enc = ? WHERE id = ?",
                (security.encrypt(password), account_id),
            )
    return {"ok": True, "id": account_id}


@router.delete("/accounts/{account_id}")
def delete_account(account_id: int) -> Any:
    """删除邮箱账号。"""
    if _row(account_id) is None:
        return _fail(404, "没有这个邮箱账号")
    with connect() as conn:
        conn.execute("DELETE FROM mail_accounts WHERE id = ?", (account_id,))
    return {"ok": True}


# ------------------------------------------------------------------ 连通性 / Magic Email


@router.post("/test")
def test_account(payload: MailTestPayload) -> Any:
    """真实连一次 SMTP 登录与 IMAP 登录，分别返回结果。"""
    row = _row(payload.id)
    if row is None:
        return _fail(404, "没有这个邮箱账号")
    if not row.get("password_enc"):
        return _fail(400, "这个邮箱账号还没保存密码或授权码", smtp=False, imap=False)
    result = magic_email.test_account(_account_for_network(row))
    if not result["ok"]:
        return _fail(400, result.get("error") or "邮箱连通性测试没通过",
                     smtp=result["smtp"], imap=result["imap"])
    return result


@router.post("/magic")
def magic_email_entry(payload: MagicMailPayload) -> Any:
    """给 blackbox@z-library.so 发信并轮询回信，取回 Z-Library 个人入口。"""
    row = _row(payload.id)
    if row is None:
        return _fail(404, "没有这个邮箱账号")
    if not row.get("password_enc"):
        return _fail(400, "这个邮箱账号还没保存密码或授权码")
    result = magic_email.send_and_wait(_account_for_network(row), payload.wait_seconds)
    if result["ok"]:
        return {
            "ok": True,
            "address": result["address"],
            "elapsed": result["elapsed"],
            "message": result.get("message", ""),
        }
    if result.get("timeout"):
        return _fail(504, result["error"], address="")
    return _fail(400, result["error"], address="")
