"""线上书库目录：导入、标签聚合、分页检索。"""
from __future__ import annotations

LIBRARY = [
    {"title": "斗破苍穹", "author": "天蚕土豆", "year": "2009", "language": "Chinese"},
    {"title": "诡秘之主", "author": "爱潜水的乌贼", "year": "2018", "language": "Chinese"},
    {"title": "盗墓笔记", "author": "南派三叔", "year": "2011"},
    {"title": "三体", "author": "刘慈欣", "year": "2008"},
    {"title": "全球通史", "author": "斯塔夫里阿诺斯", "year": "2006"},
    {"title": "斗破苍穹（典藏版）", "author": "天蚕土豆", "year": "2015"},
]


def _import(client):
    r = client.post("/api/catalog/import", json={"library": LIBRARY})
    assert r.status_code == 200, r.text
    return r.json()


def test_import_dedupes_editions(auth_client):
    body = _import(auth_client)
    assert body["ok"] is True
    # 「斗破苍穹」和「斗破苍穹（典藏版）」应视为同一本
    assert body["imported"] == 5
    assert body["skipped"] >= 1


def test_tags_are_bare_array(auth_client):
    _import(auth_client)
    r = auth_client.get("/api/catalog/tags")
    assert r.status_code == 200
    tags = r.json()
    assert isinstance(tags, list)
    names = {t["tag"] for t in tags}
    assert "男频网文" in names
    assert "悬疑盗墓推理" in names
    assert "科幻" in names
    # 「全部」在最后
    assert tags[-1]["tag"] == "全部"
    assert tags[-1]["count"] == 5


def test_list_filter_by_tag(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog", params={"tag": "科幻"}).json()
    assert body["ok"] is True
    assert body["total"] == 1
    assert body["books"][0]["title"] == "三体"


def test_list_search_by_title(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog", params={"q": "斗破"}).json()
    assert body["total"] == 1


def test_list_pagination(auth_client):
    _import(auth_client)
    page1 = auth_client.get("/api/catalog", params={"page": 1, "page_size": 2}).json()
    assert len(page1["books"]) == 2
    assert page1["pages"] == 3
    page3 = auth_client.get("/api/catalog", params={"page": 3, "page_size": 2}).json()
    assert len(page3["books"]) == 1
    assert page3["page"] == 3


def test_catalog_book_has_zlib_url(auth_client):
    _import(auth_client)
    book = auth_client.get("/api/catalog", params={"q": "三体"}).json()["books"][0]
    assert book["zlib_url"].startswith("http")
    assert book["title"] and book["author"]


def test_stats(auth_client):
    _import(auth_client)
    body = auth_client.get("/api/catalog/stats").json()
    assert body["ok"] is True
    assert body["total"] == 5
    assert isinstance(body["by_category"], dict)


def test_empty_catalog(auth_client):
    tags = auth_client.get("/api/catalog/tags").json()
    assert isinstance(tags, list)
    body = auth_client.get("/api/catalog").json()
    assert body["total"] == 0
    assert body["books"] == []
