"""书库操作：按格式筛选、格式统计、直接下载（不真的下载）。"""
from __future__ import annotations

import time

import pytest

LIBRARY = [
    {"title": "斗破苍穹", "author": "天蚕土豆", "year": "2009", "extension": "epub", "rating": 4.5},
    {"title": "诡秘之主", "author": "爱潜水的乌贼", "year": "2018", "extension": "epub", "rating": 4.8},
    {"title": "三体", "author": "刘慈欣", "year": "2008", "extension": "pdf", "rating": 5.0},
    {"title": "盗墓笔记", "author": "南派三叔", "year": "2011", "extension": "pdf"},
    {"title": "全球通史", "author": "斯塔夫里阿诺斯", "year": "2006", "extension": ""},
]


@pytest.fixture()
def fake_download(monkeypatch):
    """把 Z-Library 客户端和额度读取都替换掉，避免真的联网下载。"""
    from app.api import download as download_api
    from app.services import zlib_client

    state = {"remaining": 10}

    class FakeClient:
        def download_best(self, title, dest=None, prefer="epub"):
            return {"ok": True, "title": title, "file": f"/tmp/{title}.epub",
                    "ext": "epub", "rating": 5.0, "size": 1024, "seconds": 0.1}

    monkeypatch.setattr(zlib_client, "get_client", lambda: FakeClient())
    monkeypatch.setattr(download_api.zlib_client, "read_quota",
                        lambda: {"ok": True, "used": 0, "limit": 10,
                                 "remaining": state["remaining"]})
    return state


def _import(client):
    r = client.post("/api/catalog/import", json={"library": LIBRARY})
    assert r.status_code == 200, r.text
    return r.json()


def _wait(job_id, client, timeout=10):
    deadline = time.time() + timeout
    while time.time() < deadline:
        body = client.get(f"/api/download/{job_id}").json()
        if body["state"] in ("done", "failed"):
            return body
        time.sleep(0.05)
    raise AssertionError("下载任务没有在预期时间内结束")


def test_formats_lists_counts(auth_client):
    _import(auth_client)
    r = auth_client.get("/api/catalog/formats")
    assert r.status_code == 200
    formats = r.json()
    assert isinstance(formats, list)
    by_ext = {f["ext"]: f["count"] for f in formats}
    # 空的「全部」在最后
    assert formats[-1]["ext"] == ""
    assert by_ext["epub"] == 2
    assert by_ext["pdf"] == 2
    # 数量之和 = 「全部」
    assert formats[-1]["count"] == sum(f["count"] for f in formats[:-1])
    # 没有格式的书不进格式列表
    assert "全球通史" not in str(formats)


def test_filter_by_format(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog", params={"format": "epub"}).json()
    assert body["ok"] is True
    assert body["total"] == 2
    assert all(b["extension"] == "epub" for b in body["books"])
    titles = {b["title"] for b in body["books"]}
    assert "斗破苍穹" in titles
    assert "诡秘之主" in titles


def test_filter_case_insensitive(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog", params={"format": "EPUB"}).json()
    assert body["total"] == 2
    assert all(b["extension"] == "epub" for b in body["books"])


def test_empty_format_no_filter(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog", params={"format": ""}).json()
    # 5 本里有 1 本是隐藏分类？没有——所以 5 本全部返回
    assert body["total"] == 5
    body_all = auth_client.get("/api/catalog", params={"format": "all"}).json()
    assert body_all["total"] == 5


def test_download_quota_insufficient(auth_client, fake_download):
    fake_download["remaining"] = 0
    r = auth_client.post("/api/catalog/download", json={"titles": ["三体", "斗破苍穹"]})
    assert r.status_code == 409
    assert "额度不足" in r.json()["detail"]


def test_download_returns_job(auth_client, fake_download):
    _import(auth_client)
    r = auth_client.post("/api/catalog/download", json={"titles": ["三体", "斗破苍穹"]})
    assert r.status_code == 200
    body = r.json()
    assert body["ok"] is True
    assert body["total"] == 2
    assert body["job_id"]
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    assert result["finished"] == 2
    assert all(item["ok"] for item in result["results"])