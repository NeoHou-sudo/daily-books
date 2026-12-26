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


def _warm(args: argparse.Namespace) -> int:
    """显式预热候选缓存（会起 Playwright 抓 Z-Library 搜索，慢）——不在书单热路径里。

    书单生成现在完全离线、毫秒级；想让候选更多样，偶尔跑一次这个命令补充搜索缓存。
    """
    from collections import Counter

    from . import config
    from .db import init_db
    from .services import catalog, feedback
    from .services import recommender as r

    init_db()
    if args.douban:
        pool = r.refresh_douban_pool()
        print(f"豆瓣候选池已刷新：{len(pool)} 条")
    settings = config.load_settings()
    want = max(r.COUNT_MIN, min(r.COUNT_MAX, int(settings.get("book_count") or 10)))
    explore = float(settings.get("explore_ratio", 0.2) or 0.2)
    library = catalog.library_rows()
    downloads = catalog.download_rows()
    owned = r.owned_keys(library, downloads)
    excluded = feedback.disliked_keys()
    weights = r.family_weights(feedback.family_bias())
    quota = r.allocate_family_quota(want, weights, feedback.family_bias(), explore=explore)
    snap = catalog.snapshot()
    zrec, zhot = r.build_online_candidates(
        library, snap.get("zrecommend") or [], snap.get("zlib_hot_queries") or {},
        downloads, owned, excluded=excluded,
    )
    supplied = Counter(item.get("family") or "other" for item in [*zrec, *zhot])
    gaps = [family for family in quota if supplied[family] < quota[family]]
    keywords = r.search_keywords(
        [str(row.get("title") or "") for row in library],
        liked_authors=feedback.liked_authors(),
        wanted_families=gaps,
    )
    print(f"候选缺口方向：{gaps or '无'}；准备预热搜索词：{keywords[:args.limit]}")
    result = r.warm_search_cache(keywords, limit=args.limit)
    print(f"搜索缓存预热完成：新搜 {result['searched']} 个词，已有缓存 {result['cached']} 个词")
    return 0


def _enrich_content(args: argparse.Namespace) -> int:
    """补齐书单的豆瓣简介与高赞短评（联网，约每本 1 秒）。"""
    from .db import init_db
    from .services import book_content, recommender

    init_db()
    day = args.day or recommender._today()
    data = recommender.get_booklist(day)
    if not data or not data.get("books"):
        print(f"{day} 还没有书单，先刷新一次书单")
        return 1
    books = data["books"]
    print(f"书单 {len(books)} 本：补简介 / 短评（force={args.force}）…")
    result = book_content.enrich_books(books, force=args.force)
    print("完成：", result)
    for book in books[:]:  # 打印摘要便于确认
        key_content = book_content.get_content(book_content.core_key(book.get("title", "")))
        if key_content and (key_content.get("summary") or key_content.get("reviews")):
            print(f"  {book['title'][:26]:28} 简介 {len(key_content.get('summary') or '')} 字 · 短评 {len(key_content.get('reviews') or [])} 条")
        else:
            print(f"  {book['title'][:26]:28} （无内容）")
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

    p_warm = sub.add_parser("warm", help="显式预热搜索缓存（慢，起浏览器；书单生成本身不需要）")
    p_warm.add_argument("--limit", type=int, default=6, help="最多搜几个词，默认 6")
    p_warm.add_argument("--douban", action="store_true", help="同时刷新豆瓣候选池")
    p_warm.set_defaults(func=_warm)

    p_content = sub.add_parser("enrich-content", help="补齐书单的豆瓣简介与高赞短评（联网）")
    p_content.add_argument("--day", default="", help="哪天的书单，默认今天")
    p_content.add_argument("--force", action="store_true", help="忽略缓存强制重抓")
    p_content.set_defaults(func=_enrich_content)

    p_ver = sub.add_parser("version", help="显示版本")
    p_ver.set_defaults(func=_version)

    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
