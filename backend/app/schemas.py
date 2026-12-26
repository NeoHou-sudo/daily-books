"""请求/响应模型（所有接口共用，见 docs/API.md）。"""
from __future__ import annotations

from typing import Any, Literal

from pydantic import BaseModel, Field


# ------------------------------------------------------------------ 认证
class SetupPayload(BaseModel):
    password: str = Field(min_length=1, max_length=200)


class LoginPayload(BaseModel):
    password: str = Field(min_length=1, max_length=200)


# ------------------------------------------------------------------ 设置
class SettingsPayload(BaseModel):
    book_count: int | None = Field(default=None, ge=1, le=50)
    zlib_base: str | None = None
    download_dir: str | None = None
    format_priority: list[str] | None = None
    format_disabled: list[str] | None = None
    explore_ratio: float | None = Field(default=None, ge=0.0, le=0.5)
    preferred_families: list[str] | None = None
    auto_refill: bool | None = None
    content_auto_enrich: bool | None = None
    startup_sync: bool | None = None
    theme: str | None = None
    llm_enabled: bool | None = None
    llm_provider_id: str | None = None
    catalog_page_size: int | None = Field(default=None, ge=6, le=120)


# ------------------------------------------------------------------ Z-Library
class ZlibLoginPayload(BaseModel):
    email: str = Field(min_length=3, max_length=200)
    password: str = Field(min_length=1, max_length=200)


class AddressRefreshPayload(BaseModel):
    method: Literal["auto", "eapi", "mirror", "mail"] = "auto"


# ------------------------------------------------------------------ 邮箱
class MailAccountPayload(BaseModel):
    name: str = Field(min_length=1, max_length=80)
    email: str = Field(min_length=3, max_length=200)
    smtp_host: str = Field(min_length=1, max_length=200)
    smtp_port: int = Field(default=465, ge=1, le=65535)
    imap_host: str = Field(min_length=1, max_length=200)
    imap_port: int = Field(default=993, ge=1, le=65535)
    password: str = ""
    use_ssl: bool = True


class MailTestPayload(BaseModel):
    id: int


class MagicMailPayload(BaseModel):
    id: int
    wait_seconds: int = Field(default=180, ge=15, le=600)


# ------------------------------------------------------------------ 大模型
class LLMProviderPayload(BaseModel):
    name: str = Field(min_length=1, max_length=80)
    kind: Literal["openai", "anthropic"] = "openai"
    base_url: str = Field(min_length=1, max_length=300)
    model: str = Field(min_length=1, max_length=120)
    api_key: str = ""
    enabled: bool = True


# ------------------------------------------------------------------ 书单
class BookRefreshPayload(BaseModel):
    count: int | None = Field(default=None, ge=1, le=50)


class CatalogImportPayload(BaseModel):
    library: list[dict[str, Any]]
    downloads: list[dict[str, Any]] | None = None


# ------------------------------------------------------------------ 下载
class DownloadPayload(BaseModel):
    # Z-Library 每日下载额度上限是 10，所以一次最多 10 本
    titles: list[str] = Field(min_length=1, max_length=10)
