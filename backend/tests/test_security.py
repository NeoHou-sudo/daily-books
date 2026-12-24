"""加密与密码哈希。"""
from __future__ import annotations

from app import security


def test_encrypt_roundtrip():
    secret = "user@example.com / 超长密码·with symbols !@#$%"
    token = security.encrypt(secret)
    assert isinstance(token, bytes)
    assert secret.encode() not in token  # 密文里不能出现明文
    assert security.decrypt(token) == secret


def test_decrypt_garbage_returns_empty():
    assert security.decrypt(b"not-a-fernet-token") == ""


def test_password_hash_and_verify():
    stored = security.hash_password("hunter2")
    assert "hunter2" not in stored
    assert security.verify_password("hunter2", stored)
    assert not security.verify_password("hunter3", stored)


def test_password_hash_is_salted():
    assert security.hash_password("same") != security.hash_password("same")


def test_session_sign_and_check():
    secret = security.ensure_bootstrap_secret()
    value = security.sign_session("abc", secret, ttl_seconds=60)
    assert security.check_session(value, secret)
    assert not security.check_session(value, "different-secret")
    assert not security.check_session("garbage", secret)


def test_session_expired():
    secret = security.ensure_bootstrap_secret()
    value = security.sign_session("abc", secret, ttl_seconds=-1)
    assert not security.check_session(value, secret)


def test_mask_keeps_only_edges():
    # 占位符，不是真密钥
    assert security.mask("placeholder-key-for-test") == "pla********est"
    assert security.mask("") == ""
    assert security.mask("abc") == "***"
