#!/usr/bin/env python3
"""实时读取 Z-Library 账号今日下载额度。

下载历史页的 `.d-count` 显示「已用 / 上限」（例如下载完 10 本后是 10/10，进度条 100%）。
剩余下载量 = 上限 - 已用。只读这一个页面，不下载任何书。
凭据从 refresh_zlib.credentials() 取（环境变量或 macOS 钥匙串）。

QuotaReader 可在同一个进程里复用已登录的浏览器会话（服务器每次打开页面用），
第一次登录后后续查询只需几秒。
"""
from __future__ import annotations

import re
import time
from datetime import datetime

import refresh_zlib


def _now() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _parse_quota(page) -> tuple[int, int, str] | None:
    raw = page.locator(".dstats-info .d-count").first.inner_text()
    m = re.search(r"(\d+)\s*/\s*(\d+)", raw or "")
    if not m:
        return None
    used, limit = int(m.group(1)), int(m.group(2))
    try:
        reset_text = re.sub(
            r"\s+", " ", page.locator(".dstats-info .d-reset").first.inner_text()
        ).strip()
    except Exception:
        reset_text = ""
    return used, limit, reset_text


class QuotaReader:
    """复用同一个已登录的 Playwright 会话。只能在创建它的线程里使用。"""

    def __init__(self):
        self._pw = None
        self._browser = None
        self._ctx = None
        self._page = None

    def close(self):
        try:
            if self._ctx is not None:
                self._ctx.close()
        except Exception:
            pass
        try:
            if self._browser is not None:
                self._browser.close()
        except Exception:
            pass
        try:
            if self._pw is not None:
                self._pw.stop()
        except Exception:
            pass
        self._pw = self._browser = self._ctx = self._page = None

    def _login(self):
        page = self._page
        email, password = refresh_zlib.credentials()
        page.goto(refresh_zlib.START_URL + "login", timeout=60000,
                  wait_until="domcontentloaded")
        page.wait_for_selector("#loginForm input[name=email]", timeout=30000)
        page.fill("#loginForm input[name=email]", email)
        page.fill("#loginForm input[name=password]", password)
        page.locator("#loginForm button[name=submit], #loginForm input[name=submit]").first.click()
        deadline = time.time() + 25
        while time.time() < deadline:
            if any(c.get("name") == "remix_userkey" for c in self._ctx.cookies()):
                break
            time.sleep(0.3)
        time.sleep(0.5)

    def _ensure(self):
        if self._page is not None and not self._page.is_closed():
            return
        self.close()
        from playwright.sync_api import sync_playwright
        self._pw = sync_playwright().start()
        self._browser = self._pw.chromium.launch(
            executable_path=refresh_zlib.EDGE_BIN, headless=True,
            args=["--disable-blink-features=AutomationControlled"],
        )
        self._ctx = self._browser.new_context(
            user_agent=refresh_zlib.UA, locale="zh-CN",
            viewport={"width": 1360, "height": 900},
        )
        self._ctx.add_init_script("Object.defineProperty(navigator,'webdriver',{get:()=>undefined})")
        self._page = self._ctx.new_page()
        self._login()

    def read(self) -> dict:
        checked_at = _now()
        try:
            self._ensure()
            page = self._page
            page.goto(refresh_zlib.START_URL + "users/downloads", timeout=60000,
                      wait_until="domcontentloaded")
            try:
                page.wait_for_selector(".dstats-info .d-count", timeout=15000)
            except Exception:
                # 可能是会话过期被踢回登录页：重新登录再试一次
                self._login()
                page.goto(refresh_zlib.START_URL + "users/downloads", timeout=60000,
                          wait_until="domcontentloaded")
                page.wait_for_selector(".dstats-info .d-count", timeout=15000)
            parsed = _parse_quota(page)
            if not parsed:
                raise RuntimeError("页面上没找到今日下载额度")
            used, limit, reset_text = parsed
            return {
                "ok": True, "used": used, "limit": limit,
                "remaining": max(0, limit - used),
                "reset_text": reset_text, "checked_at": _now(),
            }
        except Exception as exc:
            # 出错后丢弃当前会话，下次请求会重新起浏览器登录
            self.close()
            return {"ok": False, "error": f"{type(exc).__name__}: {str(exc)[:200]}",
                    "checked_at": checked_at}


def read_quota() -> dict:
    """一次性读取（脚本/命令行用）。服务器请复用 QuotaReader。"""
    reader = QuotaReader()
    try:
        return reader.read()
    finally:
        reader.close()


if __name__ == "__main__":
    import json
    print(json.dumps(read_quota(), ensure_ascii=False))
