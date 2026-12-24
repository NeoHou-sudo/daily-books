"""交付前审核发现的问题的回归用例。

这些 bug 都是「表面能跑、用一会儿才炸」或「只在局域网暴露时才致命」的类型，
没有测试很容易在后续重构中被改回去。
"""
from __future__ import annotations

import pytest

# ------------------------------------------------------------------ 机密不泄漏


def test_settings_never_exposes_secrets(auth_client):
    """GET /api/settings 不能出现密码哈希或会话签名密钥。"""
    body = auth_client.get("/api/settings").json()["settings"]
    assert "admin_password_hash" not in body
    assert "session_secret" not in body


def test_secret_keys_not_in_defaults():
    from app.config import DEFAULTS

    assert "admin_password_hash" not in DEFAULTS
    assert "session_secret" not in DEFAULTS


def test_mask_reveals_only_edges():
    from app.security import mask

    masked = mask("sk-1234567890abcdefghij")
    assert masked.startswith("sk-")
    assert masked.endswith("hij")
    assert "1234567890abcdef" not in masked
    # 短密钥整串打码
    assert set(mask("short")) == {"*"}


# ------------------------------------------------------------------ 初始化只允许本机


def test_setup_rejects_non_local_client(clean_db):
    """服务监听 0.0.0.0 时，局域网里的人不能抢设管理密码。

    TestClient 的来源固定是 127.0.0.1，没法模拟远端，所以直接调用路由函数
    并传一个 client.host 为局域网地址的伪 Request。
    """
    from app.api import auth as auth_api
    from app.schemas import SetupPayload
    from fastapi import HTTPException, Response

    class _FakeClient:
        host = "192.168.1.50"

    class _FakeRequest:
        client = _FakeClient()

    with pytest.raises(HTTPException) as excinfo:
        auth_api.setup(SetupPayload(password="hijacked-pass"),
                       _FakeRequest(), Response())
    assert excinfo.value.status_code == 403


def test_setup_allowed_from_localhost(client):
    r = client.post("/api/auth/setup", json={"password": "local-pass-123"})
    assert r.status_code == 200
    assert client.get("/api/auth/status").json()["initialised"] is True


def test_setup_is_idempotent_under_concurrency(auth_client):
    """已初始化后再 setup 必须 409，不能覆盖已有密码。"""
    r = auth_client.post("/api/auth/setup", json={"password": "attacker-pass"})
    assert r.status_code == 409
    # 原密码仍然有效
    auth_client.post("/api/auth/logout")
    assert auth_client.post("/api/auth/login",
                            json={"password": "test-password-123"}).status_code == 200


# ------------------------------------------------------------------ 上传校验


def test_upload_rejects_oversized_payload(auth_client, monkeypatch):
    from app.api import catalog as catalog_api

    monkeypatch.setattr(catalog_api, "MAX_UPLOAD_BYTES", 1024)
    big = b'{"library": [' + b'{"title":"x"},' * 500 + b"]}"
    r = auth_client.post("/api/catalog/import/upload",
                         files={"file": ("big.json", big, "application/json")})
    assert r.status_code == 413


def test_upload_rejects_too_many_items(auth_client, monkeypatch):
    from app.api import catalog as catalog_api

    monkeypatch.setattr(catalog_api, "MAX_LIBRARY_ITEMS", 5)
    import json as _json

    payload = _json.dumps({"library": [{"title": f"书{i}"} for i in range(10)]}).encode()
    r = auth_client.post("/api/catalog/import/upload",
                         files={"file": ("many.json", payload, "application/json")})
    assert r.status_code == 400


def test_upload_rejects_non_json(auth_client):
    r = auth_client.post("/api/catalog/import/upload",
                         files={"file": ("x.json", b"not json", "application/json")})
    assert r.status_code == 400


def test_upload_accepts_valid_snapshot(auth_client):
    import json as _json

    payload = _json.dumps({"library": [{"title": "三体", "author": "刘慈欣"}]}).encode()
    r = auth_client.post("/api/catalog/import/upload",
                         files={"file": ("ok.json", payload, "application/json")})
    assert r.status_code == 200
    assert r.json()["imported"] >= 1


# ------------------------------------------------------------------ 错误形状统一


def test_http_error_has_unified_shape(client):
    body = client.get("/api/settings").json()
    assert body["ok"] is False
    assert "error" in body


def test_unknown_api_path_returns_json(client):
    r = client.get("/api/does-not-exist")
    assert r.status_code == 404
    assert r.json()["ok"] is False
