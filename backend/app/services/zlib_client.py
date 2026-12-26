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

import logging
import queue
import re
import sys
import threading
import time
import urllib.parse
from pathlib import Path
from typing import Any, Callable

log = logging.getLogger(__name__)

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


# ------------------------------------------------------------------ 浏览器会话持久化

def _browser_state_path():
    """Playwright 登录态（cookies）持久化路径；Z-Library 的浏览器校验每次都要
    20~60 秒，保存 cookies 后重启服务/新开页面可直接复用，不必重复过校验。"""
    from .. import config

    return config.data_home() / "zlib_browser_state.json"


def _save_browser_state(session: "ZlibSession") -> None:
    """在工作线程里把当前上下文的 storage_state 写到数据目录（600 权限）。"""
    try:
        from .. import config

        path = _browser_state_path()
        session._ctx.storage_state(path=str(path))
        config.harden(path)
    except Exception:
        pass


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
        context_kwargs: dict = {
            "user_agent": UA, "locale": "zh-CN", "viewport": {"width": 1360, "height": 900},
        }
        state_path = _browser_state_path()
        if state_path.exists():
            try:
                context_kwargs["storage_state"] = str(state_path)
            except Exception:
                pass
        self._ctx = self._browser.new_context(**context_kwargs)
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

        def _has_key() -> bool:
            try:
                return any(
                    c.get("name") == "remix_userkey"
                    for c in self.session._ctx.cookies()
                )
            except Exception:
                return False

        def work(page):
            had_key = _has_key()
            # Z-Library 现在会先返回 503 的 "Checking your browser ..." 校验页，
            # 页面里的 JS 通过后再跳转，可能持续 20~90 秒（重复尝试时更久）。
            # 如果上下文里已经带着持久化的登录 cookie，直接去下载页验证，
            # 完全跳过登录页和校验。
            if not _has_key():
                log.info("Z-Library 登录：打开登录页（可能先经过浏览器校验）")
                allowed = ("z-lib", "z-library", "1lib", "libb", "zlibrary")
                for _try in range(3):
                    try:
                        page.goto(f"{base}/login", timeout=120000, wait_until="domcontentloaded")
                    except Exception as exc:
                        log.info("Z-Library 登录：打开登录页失败 %s", type(exc).__name__)
                        time.sleep(2)
                        continue
                    host = ""
                    try:
                        from urllib.parse import urlparse

                        host = (urlparse(page.url).hostname or "").lower()
                    except Exception:
                        pass
                    if not host or any(tag in host for tag in allowed):
                        break
                    log.info("Z-Library 登录页被跳到异常域名 %s，重试", host)
                    time.sleep(2.5)
                log.info("Z-Library 登录：登录页已到（%s）", page.title()[:40])
                deadline = time.time() + 150
                form_ready = False
                while time.time() < deadline:
                    try:
                        email_input = page.locator("#loginForm input[name=email]")
                        if email_input.count() > 0 and email_input.first.is_visible():
                            form_ready = True
                            log.info("Z-Library 登录：表单可见，填写账号")
                            break
                    except Exception:
                        pass
                    if _has_key():
                        break          # 已是登录态，不需要表单
                    time.sleep(0.8)

                if form_ready and not _has_key():
                    try:
                        page.fill("#loginForm input[name=email]", email)
                        page.fill("#loginForm input[name=password]", password)
                        page.locator(
                            "#loginForm button[name=submit], #loginForm input[name=submit]"
                        ).first.click(timeout=8000, no_wait_after=True)
                        log.info("Z-Library 登录：已点击登录")
                    except Exception as exc:
                        log.info("Z-Library 登录：click 返回 %s", type(exc).__name__)
                        # 点击触发的导航/校验页跳转会让 click 等待超时；是否成功看 cookie
                        pass
                    deadline = time.time() + 150
                    while time.time() < deadline:
                        if _has_key():
                            log.info("Z-Library 登录：拿到会话 cookie")
                            break
                        time.sleep(0.8)

            if not _has_key():
                raise RuntimeError(
                    "登录未成功（没有拿到会话 cookie，可能浏览器校验未通过），"
                    "请稍后重试或检查入口地址"
                )

            # 保存登录态，后续额度查询/下载/重启服务直接复用，不必重新过校验。
            # 不再强制打开下载页验证/读额度：额度与下载页各自会按需导航；
            # 带着持久化 cookie 重启时这里直接返回，登录不再被浏览器校验拖住。
            if not had_key:
                _save_browser_state(self.session)
                try:
                    time.sleep(1.0)
                except Exception:
                    pass
            return {"profile": "", "address": base}

        result = self.session.run(work, timeout=600)
        self._logged_in = True
        return result

    def login(self, email: str, password: str) -> dict:
        """登录并保存账号（密码加密存库）。"""
        from ..db import set_secret

        info = self._login_with(email, password)
        set_secret("zlib_email", email)
        set_secret("zlib_password", password)
        result = {"email": email, "address": info["address"]}
        if isinstance(info.get("quota"), dict):
            result["quota"] = info["quota"]
        return result

    def relogin(self) -> dict:
        """强制清除旧 cookie 并重新登录。

        Z-Library 会把失效/被风控的会话跳到异常域名（zh.fuckanthropic.ru），
        这种状态下的 search 永远不会成功；必须走完整登录流程换新会话。
        """
        creds = credentials()
        if not creds:
            raise RuntimeError("尚未绑定 Z-Library 账号，无法重新登录")

        def clear(page):
            try:
                self.session._ctx.clear_cookies()
            except Exception:
                pass
            return True

        try:
            self.session.run(clear, timeout=40)
        except Exception:
            pass
        try:
            _browser_state_path().unlink(missing_ok=True)
        except Exception:
            pass
        self._logged_in = False
        info = self._login_with(*creds)
        self._logged_in = True
        return {"ok": True, "address": info.get("address") or base_url()}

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
            page.goto(f"{base}/users/downloads", timeout=90000, wait_until="domcontentloaded")
            # 额度是页面加载后异步拉取的：`.d-count` 元素早就在 DOM 里了，
            # 但文本先是空的，几秒后才变成 "0/10"；站点还可能先弹浏览器校验页。
            # 统一轮询到出现「数字/数字」为止，不依赖固定的 load 事件时序。
            raw = ""
            deadline = time.time() + 75
            while time.time() < deadline:
                try:
                    locations = page.locator(".dstats-info .d-count")
                    if locations.count() > 0:
                        raw = locations.first.inner_text() or ""
                except Exception:
                    raw = ""
                m = re.search(r"(\d+)\s*/\s*(\d+)", raw)
                if m:
                    used, limit = int(m.group(1)), int(m.group(2))
                    try:
                        reset_text = re.sub(
                            r"\s+", " ",
                            page.locator(".dstats-info .d-reset").first.inner_text(),
                        ).strip()
                    except Exception:
                        reset_text = ""
                    return {
                        "ok": True, "used": used, "limit": limit,
                        "remaining": max(0, limit - used), "reset_text": reset_text,
                        "checked_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
                    }
                try:
                    page.wait_for_timeout(1000)
                except Exception:
                    pass
            raise RuntimeError(
                f"页面上没等到下载额度（读到 {raw!r}），可能仍在校验浏览器或登录已失效"
            )

        try:
            return self.session.run(work, timeout=180)
        except Exception:
            # 额度页偶尔会读到未登录/校验状态：重新登录再来一次
            self._logged_in = False
            self._ensure_login()
            return self.session.run(work, timeout=180)

    # -- 搜索 ------------------------------------------------------------
    def search(self, title: str) -> list[dict]:
        def work(page):
            base = base_url()
            q = urllib.parse.quote(title, safe="")
            last_error: Exception | None = None
            for attempt in range(2):
                try:
                    page.goto(f"{base}/s/{q}?", timeout=90000, wait_until="domcontentloaded")
                    last_error = None
                    break
                except Exception as exc:  # noqa: BLE001
                    last_error = exc
                    if attempt == 0:
                        time.sleep(2.0)
            if last_error is not None:
                raise last_error
            # Z-Library 反爬有时会把页面跳到不相干的域名（如 zh.fuckanthropic.ru），
            # 这种页面没有 z-bookcard；必须报错触发上层重试，而不是误判成「0 条结果」。
            host = (urllib.parse.urlparse(page.url).hostname or "").lower()
            if not any(tag in host for tag in ("z-lib", "z-library", "1lib", "libb", "zlibrary")):
                raise RuntimeError(f"Z-Library 跳转到异常页面（可能触发反爬校验）：{host}")
            # 搜索页可能先弹 503 的浏览器校验页，校验通过后才渲染结果；
            # 轮询到出现结果卡片，或页面正常加载且确定无结果再返回 []。
            deadline = time.time() + 100
            empty_since: float | None = None
            while time.time() < deadline:
                try:
                    if page.locator("z-bookcard").count() > 0:
                        time.sleep(0.8)
                        return page.locator("z-bookcard").evaluate_all(CARD_JS)
                    page_title = page.title() or ""
                    if "Checking your browser" not in page_title and "Just a moment" not in page_title:
                        empty_since = empty_since or time.time()
                        if time.time() - empty_since > 4:
                            return []
                    else:
                        empty_since = None
                except Exception:
                    pass
                time.sleep(0.8)
            return []

        return self.session.run(work, timeout=260)

    def find_best(self, title: str, prefer: str = "epub") -> dict | None:
        cards = self.search(title)
        return pick_best(cards, prefer=prefer)

    # -- 下载 ------------------------------------------------------------
    def download_card(self, best: dict, title_hint: str = "",
                      dest: Path | None = None) -> dict:
        """下载一张已选好的搜索结果卡（只下载，不重复搜索）。"""
        from .. import config

        started = time.monotonic()
        dest = dest or config.download_dir()
        base = base_url()
        ext = best.get("extension") or "bin"
        href = _absolute(best["href"], base)

        def work(page):
            page.goto(href, timeout=90000, wait_until="domcontentloaded")
            page.wait_for_selector("#main, h1", timeout=45000)
            time.sleep(1.5)
            dl_url = resolve_download_url(page, ext)
            if not dl_url:
                raise RuntimeError("详情页上没找到下载链接（/dl/）")
            resp = self.session._ctx.request.get(dl_url, timeout=600000)
            return {
                "ok": bool(resp.ok),
                "status": int(resp.status),
                "headers": dict(resp.headers or {}),
                "body": resp.body(),
            }

        try:
            result = self.session.run(work, timeout=660)
        except Exception as exc:  # noqa: BLE001
            return {"ok": False, "title": best.get("title") or title_hint,
                    "error": f"{type(exc).__name__}: {exc}"}
        status = int(result.get("status") or 0)
        headers = result.get("headers") or {}
        body = result.get("body") or b""
        if not result.get("ok"):
            return {"ok": False, "title": best.get("title") or title_hint, "ext": ext,
                    "error": f"下载请求失败 HTTP {status}"}
        content_type = (headers.get("content-type") or "").lower()
        if is_rejection(content_type, body):
            snippet = re.sub(r"<[^>]+>", " ", body[:600].decode("utf-8", "replace"))
            snippet = re.sub(r"\s+", " ", snippet).strip()[:160]
            return {"ok": False, "title": best.get("title") or title_hint, "ext": ext,
                    "error": f"下载返回网页而非文件（{content_type.split(';')[0]}），"
                             f"可能登录失效或额度用尽：{snippet}"}
        disposition = headers.get("content-disposition") or ""
        filename = filename_from_disposition(disposition, best.get("title") or title_hint, ext)
        dest.mkdir(parents=True, exist_ok=True)
        target = unique_path(dest, filename)
        target.write_bytes(body)
        return {
            "ok": True,
            "title": best.get("title") or title_hint,
            "author": best.get("author") or "",
            "ext": ext,
            "rating": float(best.get("rating") or 0),
            "file": str(target),
            "size": len(body),
            "seconds": round(time.monotonic() - started, 1),
        }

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
            resp = self.session._ctx.request.get(dl_url, timeout=600000)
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

        result = self.session.run(work, timeout=660)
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
