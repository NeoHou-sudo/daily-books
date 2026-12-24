"""凭证加密与会话令牌。

- 所有密码 / API Key 落库前用 Fernet（AES-128-CBC + HMAC）加密。
- 主密钥存在数据目录的 secret.key，权限 600，首次启动自动生成。
- 管理密码用 PBKDF2-HMAC-SHA256 加盐哈希，不存明文。
"""
from __future__ import annotations

import base64
import hashlib
import hmac
import os
import secrets as pysecrets
import time

from cryptography.fernet import Fernet, InvalidToken

from . import config

PBKDF2_ROUNDS = 240_000


def _load_key() -> bytes:
    path = config.key_path()
    if path.exists():
        return path.read_bytes().strip()
    key = Fernet.generate_key()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(key)
    config.harden(path)
    return key


def _fernet() -> Fernet:
    return Fernet(_load_key())


def encrypt(plaintext: str) -> bytes:
    return _fernet().encrypt(plaintext.encode("utf-8"))


def decrypt(token: bytes) -> str:
    try:
        return _fernet().decrypt(token).decode("utf-8")
    except InvalidToken:
        # 密钥被替换或数据损坏：返回空串而不是抛异常，避免整个后台打不开
        return ""


# ------------------------------------------------------------------ 管理密码


def hash_password(password: str) -> str:
    salt = pysecrets.token_bytes(16)
    digest = hashlib.pbkdf2_hmac("sha256", password.encode("utf-8"), salt, PBKDF2_ROUNDS)
    return "pbkdf2_sha256${}${}${}".format(
        PBKDF2_ROUNDS,
        base64.b64encode(salt).decode(),
        base64.b64encode(digest).decode(),
    )


def verify_password(password: str, stored: str) -> bool:
    try:
        algo, rounds, salt_b64, digest_b64 = stored.split("$")
        if algo != "pbkdf2_sha256":
            return False
        digest = hashlib.pbkdf2_hmac(
            "sha256", password.encode("utf-8"), base64.b64decode(salt_b64), int(rounds)
        )
        return hmac.compare_digest(digest, base64.b64decode(digest_b64))
    except Exception:
        return False


# ------------------------------------------------------------------ 会话


def new_token() -> str:
    return pysecrets.token_urlsafe(32)


def sign_session(token: str, secret: str, ttl_seconds: int = 7 * 86400) -> str:
    """返回 `token.expiry.signature`，无状态会话，重启不失效。"""
    expiry = int(time.time()) + ttl_seconds
    payload = f"{token}.{expiry}"
    sig = hmac.new(secret.encode(), payload.encode(), hashlib.sha256).hexdigest()
    return f"{payload}.{sig}"


def check_session(value: str, secret: str) -> bool:
    try:
        token, expiry, sig = value.rsplit(".", 2)
        if int(expiry) < time.time():
            return False
        expected = hmac.new(secret.encode(), f"{token}.{expiry}".encode(), hashlib.sha256).hexdigest()
        return hmac.compare_digest(sig, expected)
    except Exception:
        return False


def mask(secret: str | None, keep: int = 4) -> str:
    """给前端看的脱敏串：abcd****wxyz。"""
    if not secret:
        return ""
    if len(secret) <= keep * 2:
        return "*" * len(secret)
    return f"{secret[:keep]}{'*' * 6}{secret[-keep:]}"


def ensure_bootstrap_secret() -> str:
    """会话签名密钥：首次启动生成并存进 settings（非机密，但要稳定）。"""
    from .db import get_setting, set_setting

    value = get_setting("session_secret", "")
    if not value:
        value = pysecrets.token_urlsafe(48)
        set_setting("session_secret", value)
    return value


def random_env_hint() -> str:
    return os.environ.get("DAILY_BOOKS_ADMIN_PASSWORD", "")
