"""大模型 provider 管理。"""
from __future__ import annotations

PROVIDER = {
    "name": "DeepSeek",
    "kind": "openai",
    "base_url": "https://api.deepseek.com/v1",
    "model": "deepseek-chat",
    "api_key": "sk-secret-key-123456",
    "enabled": True,
}


def test_create_and_list(auth_client):
    r = auth_client.post("/api/llm/providers", json=PROVIDER)
    assert r.status_code == 200
    provider_id = r.json()["id"]

    body = auth_client.get("/api/llm/providers").json()
    assert body["ok"] is True
    providers = body["providers"]
    assert len(providers) == 1
    item = providers[0]
    assert item["id"] == provider_id
    assert item["name"] == "DeepSeek"
    assert item["has_key"] is True
    # 密钥绝不能回明文
    assert "sk-secret-key-123456" not in str(body)
    assert "*" in item["key_mask"]


def test_update_keeps_key_when_blank(auth_client):
    pid = auth_client.post("/api/llm/providers", json=PROVIDER).json()["id"]
    payload = dict(PROVIDER, model="deepseek-reasoner", api_key="")
    assert auth_client.put(f"/api/llm/providers/{pid}", json=payload).status_code == 200

    item = auth_client.get("/api/llm/providers").json()["providers"][0]
    assert item["model"] == "deepseek-reasoner"
    assert item["has_key"] is True  # 空串不覆盖原密钥


def test_toggle_enabled(auth_client):
    pid = auth_client.post("/api/llm/providers", json=PROVIDER).json()["id"]
    assert auth_client.post(f"/api/llm/providers/{pid}/enabled?enabled=false").status_code == 200
    assert auth_client.get("/api/llm/providers").json()["providers"][0]["enabled"] is False
    auth_client.post(f"/api/llm/providers/{pid}/enabled?enabled=true")
    assert auth_client.get("/api/llm/providers").json()["providers"][0]["enabled"] is True


def test_delete(auth_client):
    pid = auth_client.post("/api/llm/providers", json=PROVIDER).json()["id"]
    assert auth_client.delete(f"/api/llm/providers/{pid}").status_code == 200
    assert auth_client.get("/api/llm/providers").json()["providers"] == []


def test_update_missing_returns_404(auth_client):
    assert auth_client.put("/api/llm/providers/999", json=PROVIDER).status_code == 404
    assert auth_client.delete("/api/llm/providers/999").status_code == 404


def test_anthropic_kind_accepted(auth_client):
    payload = dict(PROVIDER, kind="anthropic", base_url="https://api.anthropic.com/v1",
                   model="claude-sonnet-4-20250514")
    assert auth_client.post("/api/llm/providers", json=payload).status_code == 200


def test_invalid_kind_rejected(auth_client):
    assert auth_client.post("/api/llm/providers",
                            json=dict(PROVIDER, kind="bogus")).status_code == 422
