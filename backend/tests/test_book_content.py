"""豆瓣简介与高赞短评：解析、缓存、附加、搜索匹配。"""
from __future__ import annotations

from app.services import book_content as bc

SAMPLE = '''
<html><body>
<div class="indent" id="link-report"><div><style>.intro p{}</style>
<div class="intro"><p>第一段简介，讲这本书在说什么。</p><p>第二段简介，讲适合谁读。</p></div>
</div></div>
<ul>
<li class="comment-item" data-cid="3"><div class="comment"><h3>
<span class="comment-vote"><span class="vote-count">12</span></span>
<span class="comment-info"><a href="/people/3/">读者丙</a>
<span class="user-stars allstar40 rating" title="推荐"></span>
<a class="comment-time" href="/comment/3/">2024-01-03</a></span>
</h3><p class="comment-content"><span class="short">第三条评论内容。</span></p></div></li>
<li class="comment-item" data-cid="1"><div class="comment"><h3>
<span class="comment-vote"><span class="vote-count">383</span></span>
<span class="comment-info"><a href="/people/1/">读者甲</a>
<span class="user-stars allstar50 rating" title="力荐"></span>
<a class="comment-time" href="/comment/1/">2024-01-01</a></span>
</h3><p class="comment-content"><span class="short">最有用的一条评论，读完很有帮助。</span></p></div></li>
<li class="comment-item" data-cid="2"><div class="comment"><h3>
<span class="comment-vote"><span class="vote-count">99</span></span>
<span class="comment-info"><a href="/people/2/">读者乙</a>
<span class="user-stars allstar50 rating" title="力荐"></span>
<a class="comment-time" href="/comment/2/">2024-01-02</a></span>
</h3><p class="comment-content"><span class="short">第二条评论。</span></p></div></li>
<li class="comment-item" data-cid="4"><div class="comment"><h3>
<span class="comment-vote"><span class="vote-count">1</span></span>
<span class="comment-info"><a href="/people/4/">读者丁</a></span>
</h3><p class="comment-content"><span class="short">第四条评论应被截掉。</span></p></div></li>
</ul></body></html>
'''


def test_parse_summary_and_top_reviews():
    data = bc.parse_subject_page(SAMPLE, "https://book.douban.com/subject/1/")
    assert "第一段简介" in data["summary"]
    assert "第二段简介" in data["summary"]
    assert data["summary_source"] == "豆瓣简介"
    assert len(data["reviews"]) == 3                      # 最多 3 条
    assert [r["votes"] for r in data["reviews"]] == [383, 99, 12]   # 按有用数降序
    assert data["reviews"][0]["author"] == "读者甲"
    assert data["reviews"][0]["rating"] == "力荐"
    assert data["reviews"][0]["content"] == "最有用的一条评论，读完很有帮助。"
    assert data["reviews"][0]["url"].endswith("/comment/1/")
    assert "第四条评论" not in str(data)


def test_parse_empty_page_is_safe():
    data = bc.parse_subject_page("<html>nothing here</html>", "")
    assert data["summary"] == ""
    assert data["reviews"] == []


def test_enrich_book_uses_ratings_url_and_caches(clean_db, monkeypatch):
    calls = {"fetch": 0, "suggest": 0}

    def fake_fetch(url):
        calls["fetch"] += 1
        return {"douban_url": url, "summary": "很好的简介", "summary_source": "豆瓣简介",
                "reviews": [{"author": "甲", "votes": 10, "content": "不错的评论"}]}

    monkeypatch.setattr(bc, "fetch_douban_subject", fake_fetch)
    monkeypatch.setattr(bc, "suggest_douban_url", lambda *a, **k: calls.__setitem__("suggest", 1) or "")
    book = {"title": "测试书", "ratings": [{"source": "douban", "url": "https://book.douban.com/subject/9/"}]}
    result = bc.enrich_book(book)
    assert result["ok"] is True and result["cached"] is False
    assert calls == {"fetch": 1, "suggest": 0}
    # 第二次命中缓存，不再抓取
    again = bc.enrich_book(book)
    assert again["cached"] is True
    assert calls["fetch"] == 1
    # attach 给书单补字段
    books = [book, {"title": "没有缓存的书"}]
    bc.attach(books)
    assert books[0]["summary"] == "很好的简介"
    assert books[0]["reviews"][0]["content"] == "不错的评论"
    assert books[0]["content_ready"] is True
    assert books[1]["summary"] == "" and books[1]["content_ready"] is False


def test_enrich_book_without_url_uses_suggestion(clean_db, monkeypatch):
    monkeypatch.setattr(bc, "suggest_douban_url", lambda title, author="": "https://book.douban.com/subject/7/")
    monkeypatch.setattr(bc, "fetch_douban_subject", lambda url: {
        "douban_url": url, "summary": "搜到的简介", "summary_source": "豆瓣简介", "reviews": []})
    result = bc.enrich_book({"title": "无评分书", "author": "作者"})
    assert result["ok"] is True
    assert bc.get_content("无评分书")["summary"] == "搜到的简介"


def test_enrich_book_no_match_saves_error(clean_db, monkeypatch):
    monkeypatch.setattr(bc, "suggest_douban_url", lambda *a, **k: "")
    book = {"title": "完全找不到的书"}
    result = bc.enrich_book(book)
    assert result["ok"] is False
    assert bc.attach([book])[0]["summary"] == ""
    # 第二次再补也不用重新搜（除非 force）
    called = {"n": 0}
    monkeypatch.setattr(bc, "suggest_douban_url", lambda *a, **k: called.__setitem__("n", 1) or "")
    bc.enrich_book(book)
    assert called["n"] == 0


def test_enrich_book_survives_fetch_failure(clean_db, monkeypatch):
    monkeypatch.setattr(bc, "fetch_douban_subject", lambda url: (_ for _ in ()).throw(RuntimeError("boom")))
    result = bc.enrich_book({"title": "抓取失败书",
                             "ratings": [{"source": "douban", "url": "https://book.douban.com/subject/1/"}]})
    assert result["ok"] is False and "boom" in result["error"]


def test_suggest_prefers_exact_title_and_author(clean_db, monkeypatch):
    class FakeResp:
        status_code = 200
        def json(self):
            return [
                {"title": "流俗地", "url": "https://book.douban.com/subject/111/", "author_name": "[马来西亚] 黎紫书"},
                {"title": "流俗", "url": "https://book.douban.com/subject/222/", "author_name": "别人"},
                {"title": "流俗地", "url": "https://book.douban.com/subject/333/", "author_name": "黎紫書"},
            ]
    monkeypatch.setattr(bc.httpx, "get", lambda *a, **k: FakeResp())
    assert bc.suggest_douban_url("流俗地", "黎紫书") == "https://book.douban.com/subject/111/"
    assert bc.suggest_douban_url("流俗地", "") == "https://book.douban.com/subject/111/"


def test_enrich_books_counts(clean_db, monkeypatch):
    monkeypatch.setattr(bc, "suggest_douban_url", lambda *a, **k: "")
    result = bc.enrich_books([{"title": "甲"}, {"title": "乙"}], pause=0)
    assert result["checked"] == 2 and result["failed"] == 2 and result["updated"] == 0


def test_content_table_not_exported_secrets(clean_db):
    # 内容属于公开书籍信息，不涉及凭证；这里只确认 attach 不影响原字段
    book = {"title": "某书", "why": "原推荐语", "rating": 9.0}
    bc.attach([book])
    assert book["why"] == "原推荐语" and book["rating"] == 9.0
