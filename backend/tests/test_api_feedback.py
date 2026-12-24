"""口味反馈闭环。"""
from __future__ import annotations

from app.services import feedback


def test_record_like_and_dislike(auth_client):
    r = auth_client.post("/api/feedback", json={"title": "三体", "verdict": "like",
                                                "family": "scifi"})
    assert r.status_code == 200
    r = auth_client.post("/api/feedback", json={"title": "红楼梦", "verdict": "dislike",
                                                "family": "literature"})
    assert r.status_code == 200
    items = auth_client.get("/api/feedback").json()["items"]
    assert len(items) == 2
    assert {i["verdict"] for i in items} == {"like", "dislike"}


def test_same_book_updates_not_duplicates(auth_client):
    auth_client.post("/api/feedback", json={"title": "三体", "verdict": "like", "family": "scifi"})
    auth_client.post("/api/feedback", json={"title": "三体", "verdict": "dislike", "family": "scifi"})
    items = auth_client.get("/api/feedback").json()["items"]
    assert len(items) == 1
    assert items[0]["verdict"] == "dislike"


def test_editions_share_one_feedback_key(auth_client):
    auth_client.post("/api/feedback", json={"title": "斗破苍穹", "verdict": "like"})
    auth_client.post("/api/feedback", json={"title": "斗破苍穹（典藏版）", "verdict": "dislike"})
    assert len(auth_client.get("/api/feedback").json()["items"]) == 1


def test_disliked_books_are_collected(auth_client):
    auth_client.post("/api/feedback", json={"title": "红楼梦", "verdict": "dislike",
                                            "family": "literature"})
    auth_client.post("/api/feedback", json={"title": "三体", "verdict": "like", "family": "scifi"})
    disliked = feedback.disliked_keys()
    assert len(disliked) == 1
    assert "三体" not in str(disliked)


def test_family_bias_direction(auth_client):
    for i in range(3):
        auth_client.post("/api/feedback", json={"title": f"文学书{i}", "verdict": "dislike",
                                                "family": "literature"})
    bias = feedback.family_bias()
    assert bias["literature"] < 1.0  # 不喜欢的方向要降权


def test_family_bias_is_clamped(auth_client):
    for i in range(30):
        auth_client.post("/api/feedback", json={"title": f"书{i}", "verdict": "dislike",
                                                "family": "literature"})
    assert feedback.family_bias()["literature"] >= feedback.BIAS_MIN


def test_invalid_verdict_rejected(auth_client):
    r = auth_client.post("/api/feedback", json={"title": "x", "verdict": "maybe"})
    assert r.status_code == 422


def test_delete_feedback(auth_client):
    auth_client.post("/api/feedback", json={"title": "三体", "verdict": "like"})
    key = auth_client.get("/api/feedback").json()["items"][0]["title_key"]
    assert auth_client.delete(f"/api/feedback/{key}").status_code == 200
    assert auth_client.get("/api/feedback").json()["items"] == []


def test_bias_endpoint(auth_client):
    auth_client.post("/api/feedback", json={"title": "红楼梦", "verdict": "dislike",
                                            "family": "literature"})
    body = auth_client.get("/api/feedback/bias").json()
    assert body["ok"] is True
    assert body["disliked"] == 1
    assert "literature" in body["family_bias"]
