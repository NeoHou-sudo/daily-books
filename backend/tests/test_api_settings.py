"""设置接口。"""
from __future__ import annotations


def test_get_settings_has_defaults(auth_client):
    body = auth_client.get("/api/settings").json()
    assert body["ok"] is True
    assert body["settings"]["book_count"] == 10


def test_update_book_count(auth_client):
    r = auth_client.put("/api/settings", json={"book_count": 7})
    assert r.status_code == 200
    assert r.json()["settings"]["book_count"] == 7
    assert auth_client.get("/api/settings").json()["settings"]["book_count"] == 7


def test_book_count_bounds(auth_client):
    assert auth_client.put("/api/settings", json={"book_count": 0}).status_code == 422
    assert auth_client.put("/api/settings", json={"book_count": 51}).status_code == 422
    assert auth_client.put("/api/settings", json={"book_count": 1}).status_code == 200
    assert auth_client.put("/api/settings", json={"book_count": 50}).status_code == 200


def test_partial_update_keeps_other_fields(auth_client):
    auth_client.put("/api/settings", json={"book_count": 4, "format_priority": ["pdf", "epub"]})
    body = auth_client.put("/api/settings", json={"theme": "dark"}).json()["settings"]
    assert body["book_count"] == 4
    assert body["format_priority"][0] == "pdf"
    assert body["theme"] == "dark"


def test_unknown_field_is_ignored(auth_client):
    body = auth_client.put("/api/settings", json={"admin_password_hash": "hack"}).json()
    # 机密键既不能被写入，也不该出现在响应里
    assert "admin_password_hash" not in body["settings"]
