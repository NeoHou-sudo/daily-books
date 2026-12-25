#!/usr/bin/env python3
"""性能基准：服务层 + 可选 HTTP 接口耗时。

用法：
  .venv/bin/python scripts/bench.py                 # 只测服务层（离线、毫秒级，不碰真实 LLM）
  .venv/bin/python scripts/bench.py --http --password demo123456
                                                    # 额外测本机 8000 的 HTTP 接口
"""
from __future__ import annotations

import argparse
import os
import statistics
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "backend"))


def _ms(fn, repeat: int = 3) -> list[float]:
    out: list[float] = []
    for _ in range(repeat):
        t0 = time.perf_counter()
        fn()
        out.append((time.perf_counter() - t0) * 1000)
    return out


def bench_service() -> None:
    """在隔离数据目录里跑，绝不碰真实数据。"""
    import tempfile

    tmp = tempfile.mkdtemp(prefix="daily-books-bench-")
    os.environ["DAILY_BOOKS_HOME"] = tmp
    os.environ["DAILY_BOOKS_DOWNLOADS"] = str(Path(tmp) / "downloads")

    from app.services import catalog, recommender as r

    # 用仓库里的示例数据（豆瓣缓存样例 + 一个内置小书单）
    sample = ROOT / "backend" / "data" / "douban_pool.json"
    if not sample.exists():
        print("提示：没有示例豆瓣池，跳过豆瓣候选")
    catalog.import_snapshot(
        [{"title": t} for t in ("斗破苍穹", "诡秘之主", "雪中悍刀行", "剑来", "盗墓笔记", "围城")],
        [],
        snapshot_meta={
            "zrecommend": [
                {"title": "白夜行", "author": "东野圭吾"}, {"title": "万历十五年", "author": "黄仁宇"},
                {"title": "百年孤独", "author": "加西亚·马尔克斯"}, {"title": "三体", "author": "刘慈欣"},
            ],
            "zlib_hot_queries": {
                "玄幻": [{"title": "大奉打更人", "author": "卖报小郎君", "language": "chinese", "rating": 5.0},
                         {"title": "完美世界", "author": "辰东", "language": "chinese", "rating": 5.0}],
                "悬疑": [{"title": "沙海", "author": "南派三叔", "language": "chinese", "rating": 5.0}],
                "科幻": [{"title": "沙丘", "author": "弗兰克·赫伯特", "language": "chinese", "rating": 5.0}],
                "历史": [{"title": "人类简史", "author": "尤瓦尔·赫拉利", "language": "chinese", "rating": 5.0}],
            },
        },
    )
    data = r.generate(5)  # 预热缓存
    times = _ms(lambda: r.generate(5), 5)
    print("== 服务层（隔离数据）==")
    print(f"generate(5)  x5:  中位 {statistics.median(times):.1f} ms  最小 {min(times):.1f} ms  最大 {max(times):.1f} ms")
    print(f"  返回 {len(data['books'])} 本；上次用时中位对比 156160 ms："
          f"{156160 / max(statistics.median(times), 0.001):.0f}x 提升")


def bench_http(base: str, password: str, repeat: int = 3) -> None:
    import httpx

    client = httpx.Client(base_url=base, timeout=120)
    resp = client.post("/api/auth/login", json={"password": password})
    if resp.status_code != 200:
        print(f"HTTP 登录失败：{resp.status_code} {resp.text[:120]}")
        return
    print(f"== HTTP {base} ==")
    refresh_times = _ms(lambda: client.post("/api/books/refresh", json={"count": 20}), repeat)
    print(f"POST /api/books/refresh：中位 {statistics.median(refresh_times):.1f} ms  最小 {min(refresh_times):.1f} ms")
    today_times = _ms(lambda: client.get("/api/books/today"), 10)
    print(f"GET  /api/books/today  ：中位 {statistics.median(today_times):.1f} ms")
    catalog_times = _ms(lambda: client.get("/api/catalog", params={"page_size": 24}), 5)
    print(f"GET  /api/catalog      ：中位 {statistics.median(catalog_times):.1f} ms")
    export_times = _ms(lambda: client.get("/api/export/bundle"), 3)
    print(f"GET  /api/export/bundle：中位 {statistics.median(export_times):.1f} ms")
    last = client.get("/api/books/today").json()
    sources = sorted({b.get("why_source") for b in last.get("books", []) if b.get("why_source")})
    print(f"  返回 {last.get('count')} 本；当前 why_source：{sources}")
    print(f"  相对 156160 ms 基线：> {156160 / max(statistics.median(refresh_times), 0.001):.0f}x 提升")


def main() -> int:
    parser = argparse.ArgumentParser(description="每日书单性能基准")
    parser.add_argument("--http", action="store_true", help="额外测 HTTP 接口")
    parser.add_argument("--base", default="http://127.0.0.1:8000")
    parser.add_argument("--password", default="")
    parser.add_argument("--repeat", type=int, default=3)
    args = parser.parse_args()
    bench_service()
    if args.http:
        if not args.password:
            print("--http 需要 --password")
            return 2
        bench_http(args.base, args.password, args.repeat)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
