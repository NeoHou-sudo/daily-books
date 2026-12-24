"""非机密设置读写。"""
from __future__ import annotations

from fastapi import APIRouter, Depends

from .. import config
from ..schemas import SettingsPayload
from .deps import require_session

router = APIRouter(prefix="/api/settings", tags=["settings"],
                   dependencies=[Depends(require_session)])


@router.get("")
def read_settings() -> dict:
    return {"ok": True, "settings": config.load_settings()}


@router.put("")
def update_settings(payload: SettingsPayload) -> dict:
    values = payload.model_dump(exclude_none=True)
    return {"ok": True, "settings": config.save_settings(values)}
