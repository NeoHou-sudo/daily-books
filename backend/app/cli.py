"""命令行入口：daily-books serve / import / version。

不依赖任何第三方 CLI 库，只用 argparse，保证跨平台。
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path


def _serve(args: argparse.Namespace) -> int:
    import uvicorn

    print(f"数据目录：{_data_home()}")
    print(f"后台地址：http://{args.host}:{args.port}/admin")
    print(f"今日书单：http://{args.host}:{args.port}/")
    uvicorn.run("app.main:app", host=args.host, port=args.port, reload=args.reload)
    return 0


def _data_home() -> str:
    from .config import data_home

    return str(data_home())


def _import(args: argparse.Namespace) -> int:
    """导入 Z-Library 线上书库快照（library / downloads / zrecommend ...）。"""
    from .db import init_db
    from .services.catalog import import_snapshot

    path = Path(args.file).expanduser()
    if not path.exists():
        print(f"找不到文件：{path}", file=sys.stderr)
        return 1
    snapshot = json.loads(path.read_text("utf-8"))
    init_db()
    result = import_snapshot(snapshot.get("library", []), snapshot.get("downloads", []))
    print(f"导入完成：新增 {result.get('imported', 0)} 本，跳过 {result.get('skipped', 0)} 本")
    return 0


def _enrich(args: argparse.Namespace) -> int:
    """给今天书单里没有评分的书，用豆瓣搜索补分。

    豆瓣搜索是 JS 渲染的，每本约 5 秒，所以做成单独命令而不是塞进书单生成。
    结果进缓存，同一本书一周内不会重复抓。
    """
    from .db import init_db
    from .services import ratings, recommender

    init_db()
    data = recommender.get_booklist(recommender._today())
    if not data or not data.get("books"):
        print("今天还没有书单，先跑一次 daily-books serve 或刷新书单")
        return 1
    books = data["books"]
    missing = [b for b in books if not (b.get("ratings") or float(b.get("rating") or 0) > 0)]
    print(f"书单 {len(books)} 本，其中 {len(missing)} 本没有评分")
    if not missing:
        return 0
    result = ratings.enrich_missing(books, limit=args.limit)
    recommender.save_booklist(data["day"], books, data.get("pool"))
    print(f"检查 {result['checked']} 本，补上 {result['filled']} 本")
    for book in books:
        if book.get("ratings"):
            chips = " · ".join(f"{x['label']} {x['score']}" for x in book["ratings"])
            print(f"  {book['title'][:24]:26} {chips}")
    return 0


def _version(_: argparse.Namespace) -> int:
    from . import __version__

    print(f"daily-books {__version__}")
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="daily-books", description="每日书单：书单推荐 + 线上书库 + 一键下载")
    sub = parser.add_subparsers(dest="command", required=True)

    p_serve = sub.add_parser("serve", help="启动后台服务")
    p_serve.add_argument("--host", default="127.0.0.1")
    p_serve.add_argument("--port", type=int, default=8000)
    p_serve.add_argument("--reload", action="store_true")
    p_serve.set_defaults(func=_serve)

    p_import = sub.add_parser("import", help="导入 Z-Library 线上书库快照 JSON")
    p_import.add_argument("file")
    p_import.set_defaults(func=_import)

    p_enrich = sub.add_parser("enrich", help="用豆瓣搜索给没有评分的书补分（慢）")
    p_enrich.add_argument("--limit", type=int, default=8, help="最多检查几本，默认 8")
    p_enrich.set_defaults(func=_enrich)

    p_ver = sub.add_parser("version", help="显示版本")
    p_ver.set_defaults(func=_version)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
