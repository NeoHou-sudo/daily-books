"""页面路由：服务端直出静态 HTML（不做模板渲染，前端全部用原生 JS 调 /api）。"""
from __future__ import annotations

from fastapi import APIRouter
from fastapi.responses import FileResponse, JSONResponse, Response

from .. import config

router = APIRouter(tags=["pages"])

_NO_CACHE = {"Cache-Control": "no-cache"}


def _page(name: str) -> Response:
    """返回 static/ 下的 HTML；缺失时给前端一个可读的错误，而不是 500 空白页。"""
    path = config.static_dir() / name
    if not path.is_file():
        return JSONResponse({"ok": False, "error": "前端资源缺失"}, status_code=500)
    return FileResponse(path, media_type="text/html; charset=utf-8", headers=_NO_CACHE)


@router.get("/", include_in_schema=False)
def index_page() -> Response:
    return _page("index.html")


@router.get("/catalog", include_in_schema=False)
def catalog_page() -> Response:
    return _page("catalog.html")


@router.get("/admin", include_in_schema=False)
def admin_page() -> Response:
    return _page("admin.html")
