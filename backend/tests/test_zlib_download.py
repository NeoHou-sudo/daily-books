"""下载：Playwright 响应对象必须留在会话工作线程里消费。

回归背景：`download_best` 曾把 Playwright 的 APIResponse 从 `session.run()`
返回给调用方线程，再访问 `resp.ok` / `resp.body()`，触发
`Cannot switch to a different thread`，整批下载全部失败。
"""
from __future__ import annotations

import threading
from types import SimpleNamespace

from app.services import zlib_client as zc


class _ThreadBoundResponse:
    """模拟 Playwright APIResponse：任何属性/方法只能在创建它的线程访问。"""

    def __init__(self, owner_threads: set[int], body: bytes):
        self._owner_threads = owner_threads
        self._body = body

    def _check(self):
        if threading.get_ident() not in self._owner_threads:
            raise RuntimeError(
                "Cannot switch to a different thread "
                "Current: <greenlet.greenlet object> Expected: <greenlet.greenlet object>"
            )

    @property
    def ok(self) -> bool:
        self._check()
        return True

    @property
    def status(self) -> int:
        self._check()
        return 200

    @property
    def headers(self) -> dict:
        self._check()
        return {
            "content-type": "application/epub+zip",
            "content-disposition": 'attachment; filename="faketestbook.epub"',
        }

    def body(self) -> bytes:
        self._check()
        return self._body


class _FakeRequest:
    def __init__(self, owner_threads: set[int], body: bytes):
        self.owner_threads = owner_threads
        self.body_bytes = body

    def get(self, url, timeout=None):
        return _ThreadBoundResponse(self.owner_threads, self.body_bytes)


class _FakePage:
    def goto(self, *a, **k):
        pass

    def wait_for_selector(self, *a, **k):
        pass

    def evaluate(self, *a, **k):
        return [{"href": "/dl/token123", "txt": "epub download", "cls": "dlButton"}]


class _FakeSession(zc.ZlibSession):
    """固定在工作线程里创建假 page/context，不需要真的浏览器。"""

    def __init__(self):
        super().__init__("fake-download")
        self.owner_threads: set[int] = set()
        self.body = b"PK\x03\x04fake-epub-content"

    def _ensure_page(self):
        if self._page is not None:
            return
        self.owner_threads.add(threading.get_ident())
        self._page = _FakePage()
        self._ctx = SimpleNamespace(request=_FakeRequest(self.owner_threads, self.body))

    def _teardown(self):
        self._page = None
        self._ctx = None
        self._pw = None
        self._browser = None


def test_download_reads_response_inside_worker_thread(monkeypatch, tmp_path):
    session = _FakeSession()
    client = zc.ZlibClient(session)
    # 跳过真实登录与搜索：只验证「详情页 -> 下载响应 -> 落盘」这段
    monkeypatch.setattr(client, "_ensure_login", lambda: ("user@example.com", "pw"))
    monkeypatch.setattr(zc, "base_url", lambda: "https://z-lib.by")
    card = {
        "title": "假测试书", "author": "某作者", "extension": "epub",
        "rating": 4.8, "language": "zh", "year": "2024", "publisher": "",
        "filesize": "1.2 MB", "href": "/book/12345",
    }
    monkeypatch.setattr(client, "search", lambda title: [card])
    try:
        result = client.download_best("假测试书", dest=tmp_path, prefer="epub")
        assert result["ok"] is True, result
        assert result["ext"] == "epub"
        target = tmp_path / result["file"].split("/")[-1]
        assert target.exists()
        assert target.read_bytes() == session.body
        assert result["size"] == len(session.body)
    finally:
        session._teardown()


def test_response_object_would_fail_outside_worker_thread():
    """证明测试桩确实能捕获跨线程访问（防止回归测试失效）。"""
    res = _ThreadBoundResponse({-1}, b"x")  # 当前线程不可能等于 -1
    import pytest

    with pytest.raises(RuntimeError, match="Cannot switch to a different thread"):
        _ = res.body()
