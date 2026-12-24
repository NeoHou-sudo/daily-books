#!/usr/bin/env python3
"""登录 Z-Library，实时刷新 data/zlib_online.json 里的「线上书库」和「下载历史」。

只读账号里的元数据（书名、作者、年份、评分、格式等），不下载任何电子书，
不保存密码或 Cookie。账号从环境变量 ZLIB_EMAIL / ZLIB_PASS 读取，否则从
macOS 钥匙串服务 com.neo.dailybooks.zlib 读取（-a 是邮箱，-w 是密码）。

运行环境要能 import playwright：
    /Users/Apple/opt/anaconda3/bin/python3 refresh_zlib.py
"""
from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import time
from datetime import datetime
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent
SNAPSHOT_FILE = BASE_DIR / "data" / "zlib_online.json"
CONFIG_FILE = BASE_DIR / "config.json"
KEYCHAIN_SERVICE = "com.neo.dailybooks.zlib"
KEYCHAIN_ACCOUNT = "user@example.com"
EDGE_BIN = "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"
UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0"
)
START_URL = "https://z-lib.by/"


def credentials() -> tuple[str, str]:
    email = os.environ.get("ZLIB_EMAIL") or ""
    password = os.environ.get("ZLIB_PASS") or ""
    if not email:
        try:
            out = subprocess.run(
                ["security", "find-generic-password", "-s", KEYCHAIN_SERVICE, "-a",
                 KEYCHAIN_ACCOUNT, "-w"],
                capture_output=True, text=True, timeout=20,
            )
            if out.returncode == 0:
                password = password or out.stdout.rstrip("\n")
        except Exception:
            pass
    if not email:
        try:
            email = json.loads(CONFIG_FILE.read_text("utf-8")).get("zlib_account", "")
        except Exception:
            pass
    if not email or not password:
        raise SystemExit("缺少 Z-Library 账号信息：请设置 ZLIB_EMAIL / ZLIB_PASS 或写入钥匙串")
    return email, password


def normalize(v):
    if v is None:
        return None
    s = str(v).strip()
    return None if s == "" or s.lower() in ("null", "none", "undefined") else s


def book_id_of(href: str) -> str:
    m = re.search(r"/book/([^/?#]+)", href or "")
    return m.group(1) if m else ""


def normalize_language(v):
    s = normalize(v)
    if not s:
        return None
    return {
        "chinese": "Chinese", "english": "English", "russian": "Russian",
        "french": "French", "german": "German", "japanese": "Japanese",
    }.get(s.lower(), s.title())


CARD_JS = """
els => els.map(e => {
  const q = (s) => (e.querySelector(s) ? e.querySelector(s).innerText.trim() : '');
  return {
    id: e.getAttribute('id'), href: e.getAttribute('href'), title: q('[slot=title]'),
    author: q('[slot=author]'), language: e.getAttribute('language'), year: e.getAttribute('year'),
    publisher: e.getAttribute('publisher'), extension: e.getAttribute('extension'),
    filesize: e.getAttribute('filesize'), rating: e.getAttribute('rating')
  };
})
"""

ROW_JS = """
els => els.map(e => {
  const a = e.querySelector('.book-title a');
  const tds = e.querySelectorAll('td');
  return {
    item_id: e.getAttribute('data-item_id'),
    href: a ? a.getAttribute('href') : '',
    title: a ? a.innerText.trim() : '',
    date: tds[1] ? tds[1].innerText.trim().replace(/\\s+/g, ' ') : ''
  };
})
"""


def scrape_library_and_downloads(page) -> tuple[list[dict], list[dict], str]:
    """Returns (library, downloads, profile_url)."""
    page.goto(START_URL + "profile", timeout=60000, wait_until="domcontentloaded")
    for _ in range(15):
        if "/profile/" in page.url:
            break
        time.sleep(2)
    if "/profile/" not in page.url:
        raise RuntimeError(f"登录未成功，当前页面：{page.url}")
    profile_url = page.url.split("#")[0].rstrip("/")

    library: list[dict] = []
    seen: set[tuple[str, str]] = set()
    for n in range(1, 30):
        r = page.goto(f"{profile_url}/mylibrary?page={n}", timeout=60000,
                      wait_until="domcontentloaded")
        time.sleep(2.2)
        cards = page.locator("z-bookcard").evaluate_all(CARD_JS)
        if not cards:
            break
        new = 0
        for c in cards:
            title = normalize(c.get("title")) or ""
            if not title:
                continue
            k = (title, normalize(c.get("author")) or "")
            if k in seen:
                continue
            seen.add(k)
            item = {"title": title}
            if k[1]:
                item["author"] = k[1]
            for field in ("year", "publisher", "language", "extension", "filesize", "rating"):
                val = normalize(c.get(field))
                if val is not None:
                    item[field] = normalize_language(val) if field == "language" else val
            item["book_id"] = book_id_of(c.get("href") or "") or normalize(c.get("id")) or ""
            library.append(item)
            new += 1
        if new == 0:
            break

    downloads: list[dict] = []
    seen_dl: set[tuple[str, str]] = set()
    for n in range(1, 100):
        page.goto(f"{START_URL}users/downloads?page={n}", timeout=60000,
                  wait_until="domcontentloaded")
        time.sleep(2.2)
        rows = page.locator("tr.dstats-row").evaluate_all(ROW_JS)
        if not rows:
            break
        new = 0
        for row in rows:
            title = normalize(row.get("title")) or ""
            date = normalize(row.get("date")) or ""
            if not title:
                continue
            k = (title, date)
            if k in seen_dl:
                continue
            seen_dl.add(k)
            downloads.append({"date": date, "title": title,
                              "book_id": book_id_of(row.get("href") or "")})
            new += 1
        if new == 0:
            break
    return library, downloads, profile_url


def main() -> int:
    email, password = credentials()
    snapshot = {}
    if SNAPSHOT_FILE.exists():
        try:
            snapshot = json.loads(SNAPSHOT_FILE.read_text("utf-8"))
        except Exception:
            snapshot = {}

    from playwright.sync_api import sync_playwright
    with sync_playwright() as p:
        browser = p.chromium.launch(
            executable_path=EDGE_BIN, headless=True,
            args=["--disable-blink-features=AutomationControlled"],
        )
        ctx = browser.new_context(user_agent=UA, locale="zh-CN",
                                  viewport={"width": 1360, "height": 900})
        ctx.add_init_script("Object.defineProperty(navigator,'webdriver',{get:()=>undefined})")
        page = ctx.new_page()
        page.goto(START_URL + "login", timeout=60000, wait_until="domcontentloaded")
        time.sleep(2.5)
        page.fill("#loginForm input[name=email]", email)
        page.fill("#loginForm input[name=password]", password)
        page.locator("#loginForm button[name=submit], #loginForm input[name=submit]").first.click()
        time.sleep(5)
        # 登录页不一定跳转；直接去 /profile 看是否已登录成功。
        library, downloads, profile_url = scrape_library_and_downloads(page)
        ctx.close()
        browser.close()

    if not library:
        print("[refresh] 没读到线上书库，保留旧快照", file=sys.stderr)
        return 1
    now = datetime.now().astimezone()
    snapshot["captured_at"] = now.isoformat(timespec="seconds")
    snapshot["library"] = library
    snapshot["downloads"] = downloads
    snapshot["method"] = (
        f"{now.strftime('%Y-%m-%d')} 登录 Z-Library 实时读取线上书库（{len(library)} 本，"
        f"按书名+作者去重）与下载历史（{len(downloads)} 条）的元数据；"
        "Z-Recommend / 热门搜索 / Most Popular 为更早的快照。未下载任何书籍，"
        "只读元数据，不保存密码或 Cookie。"
    )
    SNAPSHOT_FILE.write_text(json.dumps(snapshot, ensure_ascii=False, indent=1), "utf-8")
    try:
        os.chmod(SNAPSHOT_FILE, 0o600)
    except OSError:
        pass
    print(f"[refresh] {now.isoformat(timespec='seconds')} 线上书库 {len(library)} 本，"
          f"下载历史 {len(downloads)} 条；profile={profile_url}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
