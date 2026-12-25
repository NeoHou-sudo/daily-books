"""离线数据导出包：结构、离线、不含机密。"""
from __future__ import annotations

from app.services import catalog, feedback, recommender
from app.services import taste as taste_svc


def test_export_bundle_shape(auth_client, clean_db):
    catalog.import_snapshot(
        [{"title": "诡秘之主", "author": "爱潜水的乌贼", "extension": "epub", "rating": 4.8}],
        [{"title": "剑来", "author": "烽火戏诸侯"}],
        snapshot_meta={"zrecommend": [{"title": "三体", "author": "刘慈欣"}],
                       "zlib_hot_queries": {"玄幻": [{"title": "完美世界", "rating": 5}]}},
    )
    feedback.set_feedback("剑来", "like", "webnovel")
    taste_svc.update([("genre", "仙侠", 1.0)], liked=True)
    recommender.generate(5)

    resp = auth_client.get("/api/export/bundle")
    assert resp.status_code == 200
    data = resp.json()
    assert data["ok"] is True
    assert data["format"] == "daily-books-bundle-v1"
    assert data["catalog"]
    assert any(row["title"] == "诡秘之主" for row in data["catalog"])
    assert data["snapshot"]["zrecommend"]
    assert data["feedback"][0]["title"] == "剑来"
    assert any(t["tag_key"] == "genre:仙侠" for t in data["tag_taste"])
    assert data["booklists"]
    assert "book_count" in data["settings"]


def test_export_bundle_contains_no_secrets(auth_client, clean_db):
    from app.db import set_secret

    set_secret("llm_key_1", "sk-super-secret-value")
    data = auth_client.get("/api/export/bundle").json()
    text = str(data)
    assert "sk-super-secret-value" not in text
    assert "password_hash" not in text
    assert "session_secret" not in text
    assert "llm_provider_id" not in (data.get("settings") or {})
    assert "admin_password_hash" not in (data.get("settings") or {})


def test_export_bundle_requires_login(client, clean_db):
    assert client.get("/api/export/bundle").status_code == 401
