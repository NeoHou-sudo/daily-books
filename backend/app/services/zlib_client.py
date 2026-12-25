"""Z-Library 浏览器客户端（Playwright）。

为什么用真实浏览器：Z-Library 的搜索、详情页和下载令牌都由前端 JS 生成，
纯 HTTP 请求拿不到 `/dl/{token}`，所以必须驱动一个真实的 Chromium 内核。

线程模型
--------
Playwright 的同步 API 有线程亲和性（greenlet 只能在自己创建它的线程里切换），
而 FastAPI 每个请求都在不同的线程池线程里执行。因此这里把每个浏览器会话固定
绑在一条**专属工作线程**上，调用方通过队列把任务投递过去并等待结果：

    ZlibSession().run(lambda page: page.title())

两个会话相互独立，互不阻塞：
- `download_session`：登录、搜索、下载（耗时长，十几秒）
- `quota_session`：只读下载额度（要快，不能被下载任务卡住）
"""
from __future__ import annotations

import queue
import re
import sys
import threading
import time
import urllib.parse
from pathlib import Path
from typing import Any, Callable

UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
)
MAGIC_EMAIL = "blackbox@z-library.so"
DEFAULT_BASE = "https://z-lib.by"

# 格式优先级：epub 最优，其余按可读性递降
FORMAT_ORDER = ["epub", "azw3", "mobi", "pdf", "fb2", "rtf", "docx", "txt"]

CARD_JS = """
els => els.map(e => ({
  title: (e.querySelector('[slot=title]') ? e.querySelector('[slot=title]').innerText : '').trim(),
  author: (e.querySelector('[slot=author]') ? e.querySelector('[slot=author]').innerText : '').trim(),
  extension: (e.getAttribute('extension') || '').toLowerCase(),
  rating: parseFloat(e.getAttribute('rating') || '0') || 0,
  language: (e.getAttribute('language') || '').toLowerCase(),
  year: e.getAttribute('year') || '',
  publisher: e.getAttribute('publisher') || '',
  filesize: e.getAttribute('filesize') || '',
  href: e.getAttribute('href') || ''
}))
"""

LINKS_JS = """
() => Array.from(document.querySelectorAll('a')).map(a => ({
  href: a.getAttribute('href') || '',
  txt: (a.innerText || '').trim().replace(/\\s+/g, ' ').slice(0, 80),
  cls: (a.className || '').toString()
}))
"""


# ------------------------------------------------------------------ 浏览器定位


def find_browser() -> str | None:
    """找一个可用的 Chromium 内核；返回 None 表示交给 Playwright 自带的。"""
    import os

    env = os.environ.get("DAILY_BOOKS_BROWSER")
    if env and Path(env).exists():
        return env

    candidates: list[str] = []
    if sys.platform == "darwin":
        candidates = [
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
    elif sys.platform == "win32":
        roots = [
            os.environ.get("PROGRAMFILES", r"C:\Program Files"),
            os.environ.get("PROGRAMFILES(X86)", r"C:\Program Files (x86)"),
            os.environ.get("LOCALAPPDATA", ""),
        ]
        for root in filter(None, roots):
            candidates += [
                str(Path(root) / "Microsoft/Edge/Application/msedge.exe"),
                str(Path(root) / "Google/Chrome/Application/chrome.exe"),
            ]
    else:
        candidates = [
            "/usr/bin/google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
        ]
    for path in candidates:
        if Path(path).exists():
            return path
    return None


# ------------------------------------------------------------------ 工具函数


def core_key(title: str) -> str:
    """标题归一化，用于判断「是不是同一本书」。"""
    text = str(title or "")
    text = re.sub(r"[（(【\[].*?[）)】\]]", "", text)
    text = re.split(r"\s+=\s+|\s+:\s+", text)[0]
    text = re.sub(r"[\s\-_—–·•:：,，.。!！?？'\"“”《》/\\|]+", "", text).lower()
    return text


def format_priority() -> list[str]:
    """从设置里读格式优先级；读不到就用内置默认值。"""
    from .. import config

    settings = config.load_settings()
    order = settings.get("format_priority") or FORMAT_ORDER
    disabled = {str(x).lower().lstrip(".") for x in (settings.get("format_disabled") or [])}
    clean = [str(x).lower().lstrip(".") for x in order if str(x).strip()]
    clean = [x for x in clean if x not in disabled]
    return clean or [x for x in FORMAT_ORDER if x not in disabled] or list(FORMAT_ORDER)


def pick_best(cards: list[dict], prefer: str | None = None,
              order: list[str] | None = None) -> dict | None:
    """挑「最符合」的版本。

    规则：按格式优先级（可在后台调）先筛格式，再在最高优先级的格式里
    按评分、中文优先排序。`prefer` 是显式指定的首选格式，会临时提到最前。
    """
    usable = [c for c in cards if c.get("title") and c.get("href")]
    if not usable:
        return None

    order = list(order or format_priority())
    if prefer:
        prefer = prefer.lower().lstrip(".")
        order = [prefer] + [x for x in order if x != prefer]
    if not order:
        order = list(FORMAT_ORDER)

    rank = {ext: len(order) - idx for idx, ext in enumerate(order)}

    def score(card: dict) -> float:
        ext = (card.get("extension") or "").lower()
        fmt_score = rank.get(ext, 0) * 8.0
        rating = min(float(card.get("rating") or 0), 5.0) * 10.0
        lang = 6.0 if card.get("language") in ("chinese", "zh", "中文") else 0.0
        return fmt_score + rating + lang

    # 只在优先级最高的那一种格式里挑；那种格式没有结果才退到全部
    for ext in order:
        bucket = [c for c in usable if (c.get("extension") or "").lower() == ext]
        if bucket:
            return max(bucket, key=score)
    return max(usable, key=score)


def tidy_filename(name: str) -> str:
    """去掉 Z-Library 塞进文件名的镜像站后缀。"""
    stem, suffix = Path(name).stem, Path(name).suffix
    stem = re.sub(r"\s*\(\s*z-?lib[a-z0-9.\-]*(?:\s*,\s*[^)]*)?\)\s*$", "", stem, flags=re.I)
    stem = re.sub(r"\s*\(\s*(?:z-?library|1lib|b-ok)[^)]*\)\s*$", "", stem, flags=re.I)
    stem = re.sub(r"\s+", " ", stem).strip(" ._-")
    return (stem or Path(name).stem) + suffix


def sanitize_filename(name: str, ext: str) -> str:
    base = re.sub(r"[\\/:*?\"<>|\x00-\x1f]", "_", name).strip(" .")
    base = re.sub(r"\s+", " ", base)[:120] or "book"
    return f"{base}.{ext or 'bin'}"


def filename_from_disposition(disposition: str, fallback: str, ext: str) -> str:
    m = re.search(r"filename\*\s*=\s*UTF-8''([^;]+)", disposition or "")
    if m:
        try:
            name = urllib.parse.unquote(m.group(1).strip().strip('"'))
            if name and Path(name).suffix:
                return tidy_filename(Path(name).name)
        except Exception:
            pass
    m = re.search(r"filename\s*=\s*\"?([^\";]+)", disposition or "")
    if m and Path(m.group(1).strip()).suffix:
        return tidy_filename(Path(m.group(1).strip()))
    return sanitize_filename(fallback, ext)


def unique_path(directory: Path, filename: str) -> Path:
    target = directory / filename
    if not target.exists():
        return target
    stem, suffix = target.stem, target.suffix
    for n in range(2, 1000):
        candidate = directory / f"{stem} ({n}){suffix}"
        if not candidate.exists():
            return candidate
    return directory / f"{stem} ({int(time.time())}){suffix}"


def is_rejection(content_type: str, body: bytes) -> bool:
    """返回的是网页（登录页/阅读器/额度提示）而不是电子书文件。"""
    if "html" in (content_type or "").lower() or "json" in (content_type or "").lower():
        return True
    head = body[:512].lstrip().lower()
    return head.startswith(b"<!doctype html") or head.startswith(b"<html")


def resolve_download_url(page, ext: str) -> str:
    """在详情页上找真正的 `/dl/{token}` 下载地址。

    页面上有两个带 `dlButton` 类的链接，其中「Read Online」的阅读器链接是幌子，
    真实下载地址在 `/dl/` 路径里；阅读器链接把地址放在 download_location 参数里作兜底。
    """
    links = page.evaluate(LINKS_JS)
    direct = [a for a in links if "/dl/" in (a.get("href") or "")]
    if direct:
        for a in direct:
            if ext and ext in (a.get("txt") or "").lower():
                return _absolute(a["href"])
        return _absolute(direct[0]["href"])
    for a in links:
        href = a.get("href") or ""
        m = re.search(r"[?&]download_location=([^&]+)", href)
        if m:
            loc = urllib.parse.unquote(m.group(1))
            if "/dl/" in loc:
                return _absolute(loc)
    return ""


def _absolute(href: str, base: str = DEFAULT_BASE) -> str:
    href = (href or "").strip()
    if not href:
        return ""
    return href if href.startswith("http") else base.rstrip("/") + "/" + href.lstrip("/")


# ------------------------------------------------------------------ 专属工作线程


class ZlibSession:
    """把一个 Playwright 会话固定在专属线程上，对外提供同步 `run()`。"""

    def __init__(self, name: str = "zlib"):
        self.name = name
        self._queue: queue.Queue = queue.Queue()
        self._thread: threading.Thread | None = None
        self._pw = None
        self._browser = None
        self._ctx = None
        self._page = None
        self._lock = threading.Lock()

    # -- 线程管理 --------------------------------------------------------
    def _ensure_thread(self) -> None:
        with self._lock:
            if self._thread is None or not self._thread.is_alive():
                self._thread = threading.Thread(
                    target=self._loop, name=f"{self.name}-worker", daemon=True
                )
                self._thread.start()

    def run(self, fn: Callable[[Any], Any], timeout: float = 300.0) -> Any:
        """把 fn(page) 投递到工作线程执行并等结果。"""
        self._ensure_thread()
        reply: queue.Queue = queue.Queue(maxsize=1)
        self._queue.put((fn, reply))
        try:
            result, error = reply.get(timeout=timeout)
        except queue.Empty:
            raise TimeoutError(f"Z-Library 操作超时（{timeout:.0f} 秒）") from None
        if error is not None:
            raise error
        return result

    def _loop(self) -> None:
        while True:
            fn, reply = self._queue.get()
            try:
                self._ensure_page()
                reply.put((fn(self._page), None))
            except BaseException as exc:  # noqa: BLE001 - 必须把异常送回调用方
                self._teardown()
                reply.put((None, exc))

    # -- 浏览器生命周期 --------------------------------------------------
    def _ensure_page(self) -> None:
        if self._page is not None and not self._page.is_closed():
            return
        from playwright.sync_api import sync_playwright

        self._teardown()
        self._pw = sync_playwright().start()
        launch_kwargs: dict = {
            "headless": True,
            "args": ["--disable-blink-features=AutomationControlled"],
        }
        browser_path = find_browser()
        if browser_path:
            launch_kwargs["executable_path"] = browser_path
        self._browser = self._pw.chromium.launch(**launch_kwargs)
        self._ctx = self._browser.new_context(
            user_agent=UA, locale="zh-CN", viewport={"width": 1360, "height": 900}
        )
        self._ctx.add_init_script(
            "Object.defineProperty(navigator,'webdriver',{get:()=>undefined})"
        )
        self._page = self._ctx.new_page()

    def _teardown(self) -> None:
        for closer in (self._ctx, self._browser):
            try:
                if closer is not None:
                    closer.close()
            except Exception:
                pass
        # Playwright 实例用 stop()，没有 close()。调用 close() 会抛 AttributeError
        # 被吞掉，事件循环留在运行态，下一次 start() 直接报 asyncio loop 错误，
        # 整个会话就此永久报废。
        try:
            if self._pw is not None:
                self._pw.stop()
        except Exception:
            pass
        self._pw = self._browser = self._ctx = self._page = None

    def close(self) -> None:
        self._teardown()


# ------------------------------------------------------------------ 高层 API


def base_url() -> str:
    """当前可用的 Z-Library 入口（由 zlib_door 发现，失败时用默认值）。"""
    try:
        from .zlib_door import current_address

        address = current_address()
        if address:
            return address.rstrip("/")
    except Exception:
        pass
    return DEFAULT_BASE


def credentials() -> tuple[str, str] | None:
    """从加密存储里取已保存的 Z-Library 账号。"""
    from ..db import get_secret

    email = get_secret("zlib_email")
    password = get_secret("zlib_password")
    if email and password:
        return email, password
    return None


class ZlibClient:
    """面向业务的同步封装；内部自己管理登录状态。"""

    def __init__(self, session: ZlibSession | None = None):
        self.session = session or download_session
        self._logged_in = False

    # -- 登录 ------------------------------------------------------------
    def _login_with(self, email: str, password: str) -> dict:
        base = base_url()

        def work(page):
            page.goto(f"{base}/login", timeout=60000, wait_until="domcontentloaded")
            page.wait_for_selector("#loginForm input[name=email]", timeout=30000)
            page.fill("#loginForm input[name=email]", email)
            page.fill("#loginForm input[name=password]", password)
            page.locator(
                "#loginForm button[name=submit], #loginForm input[name=submit]"
            ).first.click()
            deadline = time.time() + 25
            while time.time() < deadline:
                if any(c.get("name") == "remix_userkey" for c in self.session._ctx.cookies()):
                    break
                time.sleep(0.3)
            # cookie 出现不代表服务端会话已经生效，立刻跳转会读到未登录页面。
            # 实测需要再等 3 秒左右，下载页才会显示额度。
            time.sleep(3)
            page.goto(f"{base}/profile", timeout=60000, wait_until="domcontentloaded")
            for _ in range(12):
                if "/profile/" in page.url:
                    return {"profile": page.url, "address": base}
                time.sleep(1.5)
            raise RuntimeError("登录未成功（没有跳到个人页），请检查邮箱密码或入口地址")

        result = self.session.run(work, timeout=180)
        self._logged_in = True
        return result

    def login(self, email: str, password: str) -> dict:
        """登录并保存账号（密码加密存库）。"""
        from ..db import set_secret

        info = self._login_with(email, password)
        set_secret("zlib_email", email)
        set_secret("zlib_password", password)
        return {"email": email, "address": info["address"]}

    def logout(self) -> None:
        from ..db import delete_secret

        delete_secret("zlib_email")
        delete_secret("zlib_password")
        self._logged_in = False
        self.session._teardown()

    def _ensure_login(self) -> tuple[str, str]:
        creds = credentials()
        if not creds:
            raise RuntimeError("还没有登录 Z-Library，请先在后台绑定账号")
        if not self._logged_in:
            self._login_with(*creds)
        return creds

    # -- 额度 ------------------------------------------------------------
    def quota(self) -> dict:
        def work(page):
            base = base_url()
            page.goto(f"{base}/users/downloads", timeout=60000, wait_until="domcontentloaded")
            # 额度是页面加载后异步拉取的：`.d-count` 元素早就在 DOM 里了，
            # 但文本先是空的，几秒后才变成 "0/10"。只等元素会出现，
            # inner_text() 拿到空串，就会误报「登录已失效」。
            # downloads 页要等页面完全 load（含异步请求）才有额度元素，
            # domcontentloaded 之后还差好几秒。
            try:
                page.wait_for_load_state("load", timeout=30000)
            except Exception:
                pass
            try:
                page.wait_for_selector(".dstats-info .d-count", timeout=30000)
            except Exception:
                raise RuntimeError("页面上没找到今日下载额度（可能登录已失效）") from None

            raw = ""
            deadline = time.time() + 20
            while time.time() < deadline:
                try:
                    raw = page.locator(".dstats-info .d-count").first.inner_text()
                except Exception:
                    raw = ""
                if re.search(r"\d+\s*/\s*\d+", raw or ""):
                    break
                page.wait_for_timeout(800)
            m = re.search(r"(\d+)\s*/\s*(\d+)", raw or "")
            if not m:
                raise RuntimeError(f"页面上没等到下载额度（读到 {raw!r}），可能登录已失效")
            used, limit = int(m.group(1)), int(m.group(2))
            try:
                reset_text = re.sub(
                    r"\s+", " ", page.locator(".dstats-info .d-reset").first.inner_text()
                ).strip()
            except Exception:
                reset_text = ""
            return {
                "ok": True, "used": used, "limit": limit,
                "remaining": max(0, limit - used), "reset_text": reset_text,
                "checked_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
            }

        try:
            return self.session.run(work, timeout=180)
        except Exception:
            # 额度页偶尔会读到未登录状态：重新登录再来一次
            self._logged_in = False
            self._ensure_login()
            return self.session.run(work, timeout=180)

    # -- 搜索 ------------------------------------------------------------
    def search(self, title: str) -> list[dict]:
        def work(page):
            base = base_url()
            q = urllib.parse.quote(title, safe="")
            page.goto(f"{base}/s/{q}?", timeout=60000, wait_until="domcontentloaded")
            page.wait_for_selector("z-bookcard", timeout=25000)
            time.sleep(0.8)
            return page.locator("z-bookcard").evaluate_all(CARD_JS)

        return self.session.run(work, timeout=120)

    def find_best(self, title: str, prefer: str = "epub") -> dict | None:
        cards = self.search(title)
        return pick_best(cards, prefer=prefer)

    # -- 下载 ------------------------------------------------------------
    def download_best(self, title: str, dest: Path | None = None,
                      prefer: str = "epub") -> dict:
        from .. import config

        started = time.monotonic()
        dest = dest or config.download_dir()
        self._ensure_login()
        base = base_url()

        cards = self.search(title)
        best = pick_best(cards, prefer=prefer)
        if not best:
            return {"ok": False, "title": title,
                    "error": f"没找到《{title}》的可下载版本（{len(cards)} 条结果）"}

        ext = best.get("extension") or "bin"
        href = _absolute(best["href"], base)

        def work(page):
            page.goto(href, timeout=60000, wait_until="domcontentloaded")
            page.wait_for_selector("#main, h1", timeout=30000)
            time.sleep(1.5)
            dl_url = resolve_download_url(page, ext)
            if not dl_url:
                raise RuntimeError("详情页上没找到下载链接（/dl/）")
            resp = self.session._ctx.request.get(dl_url, timeout=180000)
            # 关键：Playwright 的对象绑定在创建它的线程/greenlet 上。
            # 不能把 resp 对象返回给调用方线程再访问 resp.ok / resp.body()，
            # 否则抛 "Cannot switch to a different thread"；必须在工作线程内
            # 把响应读成普通 Python 数据（bytes / dict）。
            return {
                "ok": bool(resp.ok),
                "status": int(resp.status),
                "headers": dict(resp.headers or {}),
                "body": resp.body(),
            }

        result = self.session.run(work, timeout=300)
        status = int(result.get("status") or 0)
        headers = result.get("headers") or {}
        body = result.get("body") or b""
        if not result.get("ok"):
            return {"ok": False, "title": title, "ext": ext,
                    "error": f"下载请求失败 HTTP {status}"}

        content_type = (headers.get("content-type") or "").lower()
        if is_rejection(content_type, body):
            snippet = re.sub(r"<[^>]+>", " ", body[:600].decode("utf-8", "replace"))
            snippet = re.sub(r"\s+", " ", snippet).strip()[:160]
            return {"ok": False, "title": title, "ext": ext,
                    "error": f"下载返回网页而非文件（{content_type.split(';')[0]}），"
                             f"可能登录失效或额度用尽：{snippet}"}

        disposition = headers.get("content-disposition") or ""
        filename = filename_from_disposition(disposition, best.get("title") or title, ext)
        dest.mkdir(parents=True, exist_ok=True)
        target = unique_path(dest, filename)
        target.write_bytes(body)

        return {
            "ok": True,
            "title": best.get("title") or title,
            "author": best.get("author") or "",
            "ext": ext,
            "rating": float(best.get("rating") or 0),
            "file": str(target),
            "size": len(body),
            "seconds": round(time.monotonic() - started, 1),
        }


# 两个独立会话：下载任务再慢也不影响额度查询
download_session = ZlibSession("zlib-download")
quota_session = ZlibSession("zlib-quota")

_default_client: ZlibClient | None = None
_default_lock = threading.Lock()


def get_client() -> ZlibClient:
    global _default_client
    with _default_lock:
        if _default_client is None:
            _default_client = ZlibClient(download_session)
        return _default_client


def read_quota() -> dict:
    """读额度（走独立的 quota 会话，不复用下载会话）。"""
    client = ZlibClient(quota_session)
    try:
        return client.quota()
    except Exception as exc:  # noqa: BLE001
        return {"ok": False, "error": f"{type(exc).__name__}: {exc}"}
