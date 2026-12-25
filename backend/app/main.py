"""FastAPI 应用入口。

启动：`daily-books serve`，或 `cd backend && uvicorn app.main:app`。
"""
from __future__ import annotations

from fastapi import FastAPI, HTTPException, Request
from fastapi.responses import FileResponse, JSONResponse, Response
from fastapi.staticfiles import StaticFiles

from . import __version__, config
from .api import (
    auth,
    books,
    catalog,
    download,
    export,
    feedback,
    llm,
    mail,
    pages,
    settings_api,
    zlib,
)
from .db import init_db

app = FastAPI(title="Daily Books", version=__version__, docs_url="/api/docs", redoc_url=None)

init_db()

for module in (auth, settings_api, zlib, mail, llm, books, catalog, download, export, feedback, pages):
    app.include_router(module.router)

_static = config.static_dir()
if _static.exists():
    app.mount("/static", StaticFiles(directory=str(_static)), name="static")


@app.get("/healthz", include_in_schema=False)
def healthz() -> dict:
    return {"ok": True}


@app.get("/favicon.ico", include_in_schema=False)
def favicon():
    icon = _static / "favicon.svg"
    return FileResponse(icon) if icon.exists() else Response(status_code=204)


@app.exception_handler(HTTPException)
async def http_error(request: Request, exc: HTTPException):
    """统一错误形状：`{ok:false, error}`，同时保留 `detail` 兼容旧调用方。"""
    return JSONResponse(
        {"ok": False, "error": exc.detail, "detail": exc.detail},
        status_code=exc.status_code,
        headers=getattr(exc, "headers", None),
    )


@app.exception_handler(Exception)
async def unhandled_error(request: Request, exc: Exception):
    """兜底：任何未处理异常都返回统一 JSON 形状，不把堆栈吐给前端。"""
    import logging

    logging.getLogger("app").exception("未处理异常：%s %s", request.method, request.url.path)
    return JSONResponse({"ok": False, "error": "服务器内部错误", "detail": "服务器内部错误"},
                        status_code=500)


@app.exception_handler(404)
async def not_found(request: Request, exc):  # noqa: ANN001
    if request.url.path.startswith(("/api/", "/static/")):
        return JSONResponse({"ok": False, "error": "不存在", "detail": "不存在"}, status_code=404)
    page = _static / "index.html"
    if page.exists():
        return FileResponse(page, status_code=404)
    return JSONResponse({"ok": False, "error": "不存在", "detail": "不存在"}, status_code=404)
