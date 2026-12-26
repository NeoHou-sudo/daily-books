"""下载任务：额度校验、并发保护、失败隔离（不真的下载）。"""
from __future__ import annotations

import time

import pytest


@pytest.fixture()
def fake_download(monkeypatch):
    """把 Z-Library 客户端和额度读取都替换掉，避免真的联网。"""
    from app.services import zlib_client

    state = {"remaining": 10, "fail_titles": {"坏书"}}

    class FakeClient:
        def download_best(self, title, dest=None, prefer="epub"):
            if title in state["fail_titles"]:
                return {"ok": False, "title": title, "error": "找不到 epub 版本"}
            return {"ok": True, "title": title, "file": f"/tmp/{title}.epub",
                    "ext": "epub", "rating": 5.0, "size": 1024, "seconds": 0.1}

    monkeypatch.setattr(zlib_client, "get_client", lambda: FakeClient())
    from app.api import zlib as zlib_api

    monkeypatch.setattr(zlib_api, "cached_quota",
                        lambda: {"ok": True, "used": 0, "limit": 10,
                                 "remaining": state["remaining"]})
    monkeypatch.setattr(zlib_api, "note_quota_used", lambda count=1: None)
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


def test_submit_never_opens_browser_to_read_quota(auth_client, fake_download, monkeypatch):
    """提交下载必须毫秒级返回：不能因为实时读额度（要过 Z-Library 浏览器校验）卡住。"""
    from app.api import zlib as zlib_api

    def boom(*args, **kwargs):
        raise AssertionError("提交下载不应在请求线程里打开浏览器读实时额度")

    monkeypatch.setattr(zlib_api, "cached_quota",
                        lambda: {"ok": True, "used": 2, "limit": 10, "remaining": 8})
    monkeypatch.setattr(zlib_api, "_fetch_quota", boom)
    r = auth_client.post("/api/download", json={"titles": ["好书A"]})
    assert r.status_code == 200
    body = r.json()
    assert body["remaining"] == 8
    assert _wait(body["job_id"], auth_client)["state"] == "done"


def test_result_keeps_requested_title_when_actual_book_name_differs(auth_client, fake_download, monkeypatch):
    """实际书名带副标题/套装名时，结果也要带 requested_title，前端才不会再误报失败。"""
    from app.api import download as download_api

    class RenamedClient:
        def download_best(self, title, dest=None, prefer="epub"):
            return {"ok": True, "title": "思考, 快与慢 = Thinking, Fast and Slow",
                    "file": "/tmp/thinking.epub", "ext": "epub", "rating": 5.0, "size": 100}

    monkeypatch.setattr(download_api.zlib_client, "get_client", lambda: RenamedClient())
    monkeypatch.setattr(download_api, "_regenerate_after_downloads", lambda: None)
    body = auth_client.post("/api/download", json={"titles": ["思考，快与慢"]}).json()
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    item = result["results"][0]
    assert item["ok"] is True
    assert item["title"].startswith("思考, 快与慢")
    assert item["requested_title"] == "思考，快与慢"


def test_successful_download_triggers_list_regeneration(auth_client, fake_download, monkeypatch):
    """下载成功完成后要重算今日书单，刚下载的书不能继续留在推荐里。"""
    from app.api import download as download_api

    calls = []
    monkeypatch.setattr(download_api, "_regenerate_after_downloads", lambda: calls.append("regen"))
    body = auth_client.post("/api/download", json={"titles": ["好书A"]}).json()
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    assert calls == ["regen"]


def test_download_relogins_and_retries_on_antibot_redirect(auth_client, fake_download, monkeypatch):
    """遇到 Z-Library 反爬跳转（zh.fuckanthropic.ru）要清会话重登后重试，而不是直接失败。"""
    from app.api import download as download_api

    class AntiBotOnceClient:
        def __init__(self):
            self.calls = 0
            self.relogins = 0

        def download_best(self, title, dest=None, prefer="epub"):
            self.calls += 1
            if self.calls == 1:
                raise RuntimeError("Z-Library 跳转到异常页面（可能触发反爬校验）：zh.fuckanthropic.ru")
            return {"ok": True, "title": "神墓", "file": "/tmp/神墓.epub",
                    "ext": "epub", "rating": 5.0, "size": 100}

        def relogin(self):
            self.relogins += 1
            return {"ok": True}

    client = AntiBotOnceClient()
    monkeypatch.setattr(download_api.zlib_client, "get_client", lambda: client)
    monkeypatch.setattr(download_api, "_regenerate_after_downloads", lambda: None)
    body = auth_client.post("/api/download", json={"titles": ["神墓"]}).json()
    result = _wait(body["job_id"], auth_client)
    assert result["state"] == "done"
    item = result["results"][0]
    assert item["ok"] is True and item["requested_title"] == "神墓"
    assert client.relogins == 1 and client.calls == 2
