#!/usr/bin/env python3
"""Use a real headless browser to read Z-Library's public Z-Access page.

The page sits behind a browser check, so plain HTTP requests see only the
check. This helper runs occasionally in the background and saves the domain
names that the official page itself advertises.

Run with the Python that has Playwright installed (anaconda python here).
"""

from __future__ import annotations

import json
import os
import re
import sys
import time
import urllib.parse
from pathlib import Path

BASE_DIR = Path(__file__).resolve().parent
CACHE_DIR = BASE_DIR / "cache"
CONFIG_FILE = BASE_DIR / "config.json"
STATE_FILE = CACHE_DIR / "state.json"
OUT_FILE = CACHE_DIR / "discovered.json"
EDGE_BIN = "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"
UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36 Edg/142.0.0.0"
)


def valid_hostname(host: str) -> bool:
    if not host or len(host) > 253:
        return False
    return bool(re.fullmatch(r"(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,}", host))


def host_of(url: str) -> str:
    try:
        host = urllib.parse.urlsplit(url).hostname or ""
    except Exception:
        return ""
    host = host.lower().strip(".")
    return host if valid_hostname(host) else ""


def read_json(path: Path, fallback):
    try:
        return json.loads(path.read_text("utf-8"))
    except Exception:
        return fallback


def try_hosts() -> list[str]:
    config = read_json(CONFIG_FILE, {})
    state = read_json(STATE_FILE, {})
    hosts: list[str] = []
    for value in [state.get("primary"), state.get("last_good"), *config.get("seed_gateways", []), *state.get("candidates", [])]:
        host = str(value or "").lower().strip(".")
        if valid_hostname(host) and host not in hosts:
            hosts.append(host)
    return hosts


def parse_access_info(text: str) -> tuple[list[str], list[str]]:
    """Parse the sections of the official Save access info (TXT) download."""
    main: list[str] = []
    mirrors: list[str] = []
    section = ""
    for raw in (text or "").splitlines():
        line = raw.strip()
        if not line:
            continue
        low = line.lower()
        if low.startswith("main domains"):
            section = "main"
            continue
        if low.startswith("stable user mirrors"):
            section = "mirrors"
            continue
        if section and re.match(r"^[A-Za-z].*", line) and not line.lower().startswith("http"):
            # Next heading ("Desktop APP", "Magic Email", ...)
            section = ""
            continue
        if section and ("http://" in line or "https://" in line):
            match = re.search(r"https?://\S+", line)
            host = host_of(match.group(0)) if match else ""
            if host:
                (main if section == "main" else mirrors).append(host)
    return list(dict.fromkeys(main)), list(dict.fromkeys(mirrors))


def read_zaccess(page) -> dict | None:
    """Return data if the current page is the real Z-Access page, else None."""
    try:
        text = page.locator("body").inner_text(timeout=1000)
    except Exception:
        return None
    if "stay connected" not in text or "Z-Access" not in text:
        return None
    if "Suspected Phishing" in text or "Access Denied" in text:
        return None

    anchors = page.locator("a[href]").evaluate_all(
        "els => els.map(a => ({text:(a.innerText || '').trim().replace(/\\s+/g, ' '), href:a.href}))"
    )
    official_website = ""
    for anchor in anchors:
        if "open official website" in anchor.get("text", "").lower():
            official_website = host_of(anchor.get("href", ""))
            break

    info_text = ""
    try:
        info_text = page.evaluate(
            """async () => {
              try {
                const r = await fetch('/access-info', {credentials: 'include'});
                if (!r.ok) return '';
                return await r.text();
              } catch (e) { return ''; }
            }"""
        )
    except Exception:
        info_text = ""
    main_domains, mirrors = parse_access_info(info_text)

    # The footer itself also names the three current web domains. Keep them too.
    for anchor in anchors:
        href = anchor.get("href", "")
        if not href.startswith("https://"):
            continue
        h = host_of(href)
        if h and re.fullmatch(r"(?:[a-z0-9-]+\.)?(?:z-lib|z-library)\.[a-z]{2,}", h):
            if h not in main_domains:
                main_domains.append(h)

    domains: list[str] = []
    for h in [official_website, *main_domains, *mirrors]:
        if h and h not in domains:
            domains.append(h)
    if not domains:
        return None
    return {
        "official_website": official_website,
        "main_domains": main_domains,
        "mirrors": mirrors,
        "domains": domains,
    }


def main() -> int:
    try:
        from playwright.sync_api import sync_playwright
    except Exception as exc:
        print(json.dumps({"ok": False, "error": f"playwright unavailable: {exc}"}))
        return 1

    hosts = try_hosts()
    started = time.monotonic()
    with sync_playwright() as p:
        browser = p.chromium.launch(
            executable_path=EDGE_BIN,
            headless=True,
            args=["--no-sandbox", "--disable-blink-features=AutomationControlled"],
        )
        found = None
        source_host = ""
        try:
            for host in hosts[:14]:
                if time.monotonic() - started > 75:
                    break
                context = browser.new_context(user_agent=UA, viewport={"width": 1280, "height": 900}, locale="zh-CN")
                context.add_init_script("Object.defineProperty(navigator, 'webdriver', {get: () => undefined})")
                page = context.new_page()
                try:
                    page.goto(f"https://{host}/z-access", wait_until="domcontentloaded", timeout=20000)
                    deadline = time.monotonic() + 16
                    while time.monotonic() < deadline:
                        page.wait_for_timeout(800)
                        candidate = read_zaccess(page)
                        if candidate:
                            found = candidate
                            source_host = host
                            break
                        try:
                            t = page.title()
                        except Exception:
                            t = ""
                        if "Suspected Phishing" in t:
                            break
                except Exception:
                    pass
                finally:
                    context.close()
                if found:
                    break
        finally:
            browser.close()

    if not found:
        print(json.dumps({"ok": False, "error": "no Z-Access page could be read"}, ensure_ascii=False))
        return 1
    out = {
        "ok": True,
        "fetched_at": time.time(),
        "source_host": source_host,
        **found,
    }
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    tmp = OUT_FILE.with_suffix(".json.tmp")
    tmp.write_text(json.dumps(out, ensure_ascii=False, indent=2), "utf-8")
    os.replace(tmp, OUT_FILE)
    print(json.dumps(out, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
