"""大模型调用：OpenAI 兼容协议 + Anthropic 协议。

后台可绑定任意 OpenAI 兼容服务（DeepSeek / Kimi / 通义 / 本地 Ollama 等），
只需填 base_url + model + api_key。未配置时 `chat()` 抛 `LLMNotConfigured`，
调用方负责回退到模板文案。
"""
from __future__ import annotations

import time
from typing import Any

import httpx

from ..db import get_secret, has_secret

# 实测 sensenova 首次请求可能超过 60 秒（DNS/TLS 冷启动），
# 所以超时放宽到 120 秒，并且失败后重试一次。
TIMEOUT = 120.0
RETRIES = 1


class LLMNotConfigured(RuntimeError):
    """没有可用的大模型配置。"""


class LLMError(RuntimeError):
    """调用失败（网络、鉴权、返回格式）。"""


def _row_to_config(row: dict) -> dict:
    return {
        "id": row["id"],
        "name": row["name"],
        "kind": row["kind"],
        "base_url": row["base_url"].rstrip("/"),
        "model": row["model"],
        "enabled": bool(row["enabled"]),
    }


def active_provider() -> dict | None:
    """按 settings.llm_provider_id 取启用的 provider；没指定就取第一个启用的。"""
    from .. import config
    from ..db import connect

    settings = config.load_settings()
    if not settings.get("llm_enabled"):
        return None
    wanted = str(settings.get("llm_provider_id") or "")
    with connect() as conn:
        rows = [dict(r) for r in conn.execute(
            "SELECT * FROM llm_providers WHERE enabled = 1 ORDER BY id"
        ).fetchall()]
    if not rows:
        return None
    for row in rows:
        if wanted and str(row["id"]) == wanted:
            return _row_to_config(row)
    return _row_to_config(rows[0])


def _key_for(provider_id: int) -> str:
    return get_secret(f"llm_key_{provider_id}") or ""


def chat(messages: list[dict[str, str]], temperature: float = 0.7,
         provider: dict | None = None) -> str:
    """发一次对话，返回纯文本。失败抛 LLMError。"""
    provider = provider or active_provider()
    if not provider:
        raise LLMNotConfigured("未启用大模型")
    api_key = _key_for(provider["id"])
    if not api_key:
        raise LLMNotConfigured(f"「{provider['name']}」没有配置 API Key")

    call = (_call_anthropic if provider["kind"] == "anthropic" else _call_openai)
    last_error: LLMError | None = None
    for attempt in range(RETRIES + 1):
        try:
            return call(provider, api_key, messages, temperature)
        except LLMError as exc:
            last_error = exc
            if attempt < RETRIES:
                time.sleep(1.5)  # 首次请求常见的是冷启动超时，重试通常就过了
    raise last_error or LLMError("大模型调用失败")


def _call_openai(provider: dict, api_key: str, messages: list[dict], temperature: float) -> str:
    url = f"{provider['base_url']}/chat/completions"
    headers = {"Authorization": f"Bearer {api_key}", "Content-Type": "application/json"}
    body: dict[str, Any] = {
        "model": provider["model"],
        "messages": messages,
        "temperature": temperature,
    }
    try:
        with httpx.Client(timeout=TIMEOUT) as client:
            resp = client.post(url, headers=headers, json=body)
    except httpx.HTTPError as exc:
        raise LLMError(f"请求失败：{type(exc).__name__}: {exc}") from exc
    if resp.status_code >= 400:
        raise LLMError(f"HTTP {resp.status_code}：{_brief(resp)}")
    try:
        data = resp.json()
        return str(data["choices"][0]["message"]["content"]).strip()
    except Exception as exc:
        raise LLMError(f"返回格式无法解析：{_brief(resp)}") from exc


def _call_anthropic(provider: dict, api_key: str, messages: list[dict], temperature: float) -> str:
    url = f"{provider['base_url']}/messages"
    headers = {
        "x-api-key": api_key,
        "anthropic-version": "2023-06-01",
        "Content-Type": "application/json",
    }
    system = "\n".join(m["content"] for m in messages if m.get("role") == "system")
    convo = [m for m in messages if m.get("role") != "system"]
    body: dict[str, Any] = {
        "model": provider["model"],
        "max_tokens": 512,
        "temperature": temperature,
        "messages": convo,
    }
    if system:
        body["system"] = system
    try:
        with httpx.Client(timeout=TIMEOUT) as client:
            resp = client.post(url, headers=headers, json=body)
    except httpx.HTTPError as exc:
        raise LLMError(f"请求失败：{type(exc).__name__}: {exc}") from exc
    if resp.status_code >= 400:
        raise LLMError(f"HTTP {resp.status_code}：{_brief(resp)}")
    try:
        data = resp.json()
        parts = data["content"]
        return "".join(p.get("text", "") for p in parts if p.get("type") == "text").strip()
    except Exception as exc:
        raise LLMError(f"返回格式无法解析：{_brief(resp)}") from exc


def _brief(resp: httpx.Response) -> str:
    text = (resp.text or "").strip().replace("\n", " ")
    return text[:200]


def test_provider(provider: dict) -> dict:
    """连通性测试：让模型回一句固定的话。"""
    started = time.monotonic()
    reply = chat(
        [
            {"role": "system", "content": "你是一个简洁的助手，只回答一个短句。"},
            {"role": "user", "content": "用一句中文确认你在线。"},
        ],
        temperature=0.2,
        provider=provider,
    )
    return {"model": provider["model"], "reply": reply[:200],
            "elapsed": round(time.monotonic() - started, 2)}


def has_any_key(provider_id: int) -> bool:
    return has_secret(f"llm_key_{provider_id}")
