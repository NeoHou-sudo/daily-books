"""线上书库目录接口：标签、列表、导入、统计。"""
from __future__ import annotations

import json

from fastapi import APIRouter, Depends, File, HTTPException, Query, UploadFile

from ..schemas import CatalogImportPayload, DownloadPayload
from ..services import catalog
from .deps import require_session

router = APIRouter(prefix="/api/catalog", tags=["catalog"], dependencies=[Depends(require_session)])


@router.get("/tags")
def tags() -> list[dict]:
    """按分类聚合的标签，数量降序，末尾含「全部」。"""
    return catalog.tags()


@router.get("/formats")
def formats() -> list[dict]:
    """按格式聚合的格式，数量降序，末尾含「全部」。

    供书库页做「按格式筛选」按钮，空 `ext` 表示「全部」。
    """
    return catalog.formats()


@router.get("")
def list_books(tag: str = Query(default="", description="分类标签，空或「全部」表示不过滤"),
               q: str = Query(default="", description="标题/作者模糊匹配"),
               format: str = Query(default="", description="格式筛选，空或「all」表示不过滤"),
               page: int = Query(default=1, ge=1),
               page_size: int = Query(default=24, ge=1, le=120)) -> dict:
    """目录列表：按标签过滤 + 关键词模糊匹配 + 格式筛选，分页返回。"""
    return catalog.search(tag=tag, q=q, format=format, page=page, page_size=page_size)


@router.post("/import")
def import_snapshot(payload: CatalogImportPayload) -> dict:
    """导入 Z-Library 线上书库快照（按 core_key 去重）。

    除了契约里的 `library` / `downloads`，也接受完整快照里的
    `zrecommend` / `zlib_hot_queries` / `captured_at` 等字段，一并存给推荐模块。
    """
    meta = payload.model_dump()
    extra = getattr(payload, "__pydantic_extra__", None)
    if isinstance(extra, dict):
        meta.update(extra)
    result = catalog.import_snapshot(
        payload.library,
        payload.downloads,
        snapshot_meta=meta,
    )
    return {"ok": True, "imported": result["imported"], "skipped": result["skipped"]}


@router.get("/stats")
def stats() -> dict:
    """目录概况：总数、分类分布、最近导入时间。"""
    return catalog.stats()


MAX_UPLOAD_BYTES = 20 * 1024 * 1024  # 线上书库快照一般几百 KB，20MB 足够
MAX_LIBRARY_ITEMS = 100_000  # 防止 20MB 的 JSON 里塞几十万条把内存和 CPU 吃满
_READ_CHUNK = 256 * 1024


@router.post("/import/upload")
async def import_upload(file: UploadFile = File(...)) -> dict:
    """上传 Z-Library 线上书库快照 JSON（multipart，字段名 `file`）。

    后台「导入线上书库」用这个：用户不需要把文件放到服务端磁盘上。
    分块读取、边读边计数，超限立刻 413，不把超大文件整个读进内存。
    """
    chunks: list[bytes] = []
    total = 0
    while True:
        chunk = await file.read(_READ_CHUNK)
        if not chunk:
            break
        total += len(chunk)
        if total > MAX_UPLOAD_BYTES:
            raise HTTPException(413, f"文件太大（上限 {MAX_UPLOAD_BYTES // 1024 // 1024}MB）")
        chunks.append(chunk)
    if not chunks:
        raise HTTPException(400, "上传的文件是空的")
    try:
        data = json.loads(b"".join(chunks).decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise HTTPException(400, "不是合法的 JSON 文件") from exc
    if not isinstance(data, dict) or not isinstance(data.get("library"), list):
        raise HTTPException(400, "快照格式不对：顶层需要 library 数组")
    if len(data["library"]) > MAX_LIBRARY_ITEMS:
        raise HTTPException(400, f"书库条目太多（上限 {MAX_LIBRARY_ITEMS} 条）")
    result = catalog.import_snapshot(
        data["library"],
        data.get("downloads") or [],
        snapshot_meta=data,
    )
    return {"ok": True, "imported": result["imported"], "skipped": result["skipped"]}


@router.post("/download")
def catalog_download(payload: DownloadPayload) -> dict:
    """书库「直接下载」：按书名批量下载，复用 `/api/download` 的 job 机制。

    不重写额度校验与并发控制，直接转发到共享的建任务入口，
    返回形状与 `/api/download` 一致：`{ok, job_id, total, remaining}`。
    """
    from .download import create_download_job

    return create_download_job(payload.titles)
