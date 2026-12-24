"""认证与会话。"""
from __future__ import annotations


def test_status_before_setup(client):
    r = client.get("/api/auth/status")
    assert r.status_code == 200
    body = r.json()
    assert body["initialised"] is False
    assert body["logged_in"] is False


def test_protected_endpoint_requires_login(client):
    assert client.get("/api/settings").status_code == 401
    assert client.get("/api/catalog").status_code == 401
    assert client.get("/api/zlib/status").status_code == 401


def test_setup_then_login(client):
    assert client.post("/api/auth/setup", json={"password": "abc123"}).status_code == 200
    assert client.get("/api/auth/status").json()["initialised"] is True
    # 已经初始化过，再 setup 应 409（密码长度合法时才会走到「已初始化」判断）
    assert client.post("/api/auth/setup", json={"password": "another-pass"}).status_code == 409
    # setup 成功后自动登录，可以访问受保护接口
    assert client.get("/api/settings").status_code == 200


def test_short_password_rejected(client):
    assert client.post("/api/auth/setup", json={"password": "123"}).status_code == 400


def test_wrong_password_rejected(client):
    client.post("/api/auth/setup", json={"password": "correct-password"})
    client.post("/api/auth/logout")
    r = client.post("/api/auth/login", json={"password": "wrong"})
    assert r.status_code == 401
    assert client.get("/api/settings").status_code == 401


def test_logout_invalidates_session(client):
    client.post("/api/auth/setup", json={"password": "abc123"})
    assert client.get("/api/settings").status_code == 200
    client.post("/api/auth/logout")
    assert client.get("/api/settings").status_code == 401


def test_login_before_setup(client):
    assert client.post("/api/auth/login", json={"password": "x"}).status_code == 409


def test_pages_are_public(client):
    for path in ("/", "/catalog", "/admin", "/healthz"):
        assert client.get(path).status_code == 200
