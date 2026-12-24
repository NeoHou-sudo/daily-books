"""大模型 provider 管理。"""
from __future__ import annotations

import time

from fastapi import APIRouter, Depends, HTTPException

from .. import security
from ..db import connect, delete_secret, get_secret, set_secret
from ..schemas import LLMProviderPayload
from ..services import llm as llm_service
from .deps import require_session

router = APIRouter(prefix="/api/llm", tags=["llm"],
                   dependencies=[Depends(require_session)])


def _public(row: dict) -> dict:
    key = get_secret(f"llm_key_{row['id']}") or ""
    return {
        "id": row["id"],
        "name": row["name"],
        "kind": row["kind"],
        "base_url": row["base_url"],
        "model": row["model"],
        "enabled": bool(row["enabled"]),
        "has_key": bool(key),
        "key_mask": security.mask(key),
    }


def _fetch(provider_id: int) -> dict:
    with connect() as conn:
        row = conn.execute("SELECT * FROM llm_providers WHERE id = ?", (provider_id,)).fetchone()
    if row is None:
        raise HTTPException(404, "没有这个大模型配置")
    return dict(row)


@router.get("/providers")
def list_providers() -> dict:
    with connect() as conn:
        rows = [dict(r) for r in conn.execute(
            "SELECT * FROM llm_providers ORDER BY id").fetchall()]
    return {"ok": True, "providers": [_public(r) for r in rows]}


@router.post("/providers")
def upsert_provider(payload: LLMProviderPayload) -> dict:
    with connect() as conn:
        cur = conn.execute(
            "INSERT INTO llm_providers(name, kind, base_url, model, enabled, created_at) "
            "VALUES(?,?,?,?,?,?)",
            (payload.name, payload.kind, payload.base_url.rstrip("/"),
             payload.model, 1 if payload.enabled else 0, time.time()),
        )
        provider_id = int(cur.lastrowid)
    if payload.api_key:
        set_secret(f"llm_key_{provider_id}", payload.api_key)
    return {"ok": True, "id": provider_id}


@router.put("/providers/{provider_id}")
def update_provider(provider_id: int, payload: LLMProviderPayload) -> dict:
    """更新 provider；`api_key` 为空串表示保留原密钥。也用于启用/停用。"""
    _fetch(provider_id)
    with connect() as conn:
        conn.execute(
            "UPDATE llm_providers SET name = ?, kind = ?, base_url = ?, model = ?, "
            "enabled = ? WHERE id = ?",
            (payload.name, payload.kind, payload.base_url.rstrip("/"),
             payload.model, 1 if payload.enabled else 0, provider_id),
        )
    if payload.api_key:
        set_secret(f"llm_key_{provider_id}", payload.api_key)
    return {"ok": True, "id": provider_id}


@router.post("/providers/{provider_id}/enabled")
def toggle_provider(provider_id: int, enabled: bool = True) -> dict:
    """单独切换启用状态，前端列表里的开关用这个。"""
    _fetch(provider_id)
    with connect() as conn:
        conn.execute("UPDATE llm_providers SET enabled = ? WHERE id = ?",
                     (1 if enabled else 0, provider_id))
    return {"ok": True, "id": provider_id, "enabled": enabled}


@router.delete("/providers/{provider_id}")
def delete_provider(provider_id: int) -> dict:
    _fetch(provider_id)
    with connect() as conn:
        conn.execute("DELETE FROM llm_providers WHERE id = ?", (provider_id,))
    delete_secret(f"llm_key_{provider_id}")
    return {"ok": True}


@router.post("/providers/{provider_id}/test")
def test_provider(provider_id: int) -> dict:
    row = _fetch(provider_id)
    try:
        result = llm_service.test_provider(llm_service._row_to_config(row))
    except llm_service.LLMNotConfigured as exc:
        raise HTTPException(400, str(exc)) from exc
    except llm_service.LLMError as exc:
        raise HTTPException(400, str(exc)) from exc
    return {"ok": True, **result}
