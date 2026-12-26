"""测试夹具：每个测试用独立的临时数据目录，绝不碰真实数据。"""
from __future__ import annotations

import os
import tempfile
from pathlib import Path

import pytest


@pytest.fixture(scope="session", autouse=True)
def _isolated_home():
    """整个测试会话使用临时 DAILY_BOOKS_HOME。"""
    tmp = tempfile.mkdtemp(prefix="daily-books-test-")
    os.environ["DAILY_BOOKS_HOME"] = tmp
    os.environ["DAILY_BOOKS_DOWNLOADS"] = str(Path(tmp) / "downloads")
    os.environ["DAILY_BOOKS_NO_AUTO_ENRICH"] = "1"   # 测试不联网补简介/短评
    os.environ["DAILY_BOOKS_NO_AUTO_SYNC"] = "1"     # 测试不在启动时联网刷新书库
    yield Path(tmp)
    # 不主动删除，方便失败时排查；系统临时目录会自己清理


@pytest.fixture()
def clean_db():
    """清空数据表，保证用例之间互不影响。"""
    from app.db import connect, init_db

    init_db()
    with connect() as conn:
        # search_cache / tag_taste 是服务层懒建的表，可能还不存在，逐个容错
        for table in ("settings", "secrets", "llm_providers", "mail_accounts",
                      "downloads", "booklists", "door_state", "catalog_books",
                      "feedback", "tag_taste", "search_cache", "book_content"):
            try:
                conn.execute(f"DELETE FROM {table}")
            except Exception:
                pass
    yield


@pytest.fixture()
def client(clean_db):
    from app.main import app
    from fastapi.testclient import TestClient

    # 模拟「用户在本机浏览器操作」：/api/auth/setup 只允许本机来源，
    # 而 TestClient 默认的 client.host 是 testclient，会被 403 挡住。
    with TestClient(app, client=("127.0.0.1", 54321)) as c:
        yield c


@pytest.fixture()
def auth_client(client):
    """已登录的管理员客户端。"""
    client.post("/api/auth/setup", json={"password": "test-password-123"})
    client.post("/api/auth/login", json={"password": "test-password-123"})
    return client
