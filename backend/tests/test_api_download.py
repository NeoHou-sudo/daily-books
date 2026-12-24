"""下载任务：额度校验、并发保护、失败隔离（不真的下载）。"""
from __future__ import annotations

import time

import pytest


@pytest.fixture()
def fake_download(monkeypatch):
    """把 Z-Library 客户端和额度读取都替换掉，避免真的联网。"""
    from app.api import download as download_api
    from app.services import zlib_client

    state = {"remaining": 10, "fail_titles": {"坏书"}}

    class FakeClient:
        def download_best(self, title, dest=None, prefer="epub"):
            if title in state["fail_titles"]:
                return {"ok": False, "title": title, "error": "找不到 epub 版本"}
            return {"ok": True, "title": title, "file": f"/tmp/{title}.epub",
                    "ext": "epub", "rating": 5.0, "size": 1024, "seconds": 0.1}

    monkeypatch.setattr(zlib_client, "get_client", lambda: FakeClient())
    monkeypatch.setattr(download_api.zlib_client, "read_quota",
                        lambda: {"ok": True, "used": 0, "limit": 10,
                                 "remaining": state["remaining"]})
    return state


def _wait(job_id, client, timeout=10):
    deadline = time.time() + timeout
    while time.time() < deadline:
        body = client.get(f"/api/download/{job_id}").json()
        if body["state"] in ("done", "failed"):
            return body
        time.sleep(0.05)
    raise AssertionError("下载任务没有在预期时间内结束")


def test_download_success(auth_client, fake_download):
    r = auth_client.post("/api/download", json={"titles": ["好书A", "好书B"]})
    assert r.status_code == 200
    body = r.json()
    assert body["total"] == 2
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    assert result["finished"] == 2
    assert all(item["ok"] for item in result["results"])


def test_one_failure_does_not_abort_batch(auth_client, fake_download):
    body = auth_client.post("/api/download", json={"titles": ["好书A", "坏书"]}).json()
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    assert result["results"][0]["ok"] is True
    assert result["results"][1]["ok"] is False
    assert "找不到" in result["results"][1]["error"]


def test_quota_insufficient(auth_client, fake_download):
    fake_download["remaining"] = 1
    r = auth_client.post("/api/download", json={"titles": ["A", "B"]})
    assert r.status_code == 409
    assert "额度不足" in r.json()["detail"]


def test_too_many_titles_rejected(auth_client, fake_download):
    r = auth_client.post("/api/download", json={"titles": [f"书{i}" for i in range(11)]})
    assert r.status_code == 422


def test_unknown_job_404(auth_client, fake_download):
    assert auth_client.get("/api/download/nonexistent").status_code == 404


def test_history_records_results(auth_client, fake_download):
    body = auth_client.post("/api/download", json={"titles": ["历史书"]}).json()
    _wait(body["job_id"], auth_client)
    items = auth_client.get("/api/download/history").json()["items"]
    assert any(item["title"] == "历史书" and item["ok"] for item in items)
