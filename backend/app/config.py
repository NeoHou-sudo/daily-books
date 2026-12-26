"""运行路径与配置读写。

跨平台数据目录（不依赖 platformdirs，只用标准库）：
- Windows: %APPDATA%\\DailyBooks
- macOS:   ~/Library/Application Support/DailyBooks
- Linux:   $XDG_DATA_HOME/daily-books 或 ~/.local/share/daily-books

可用环境变量 DAILY_BOOKS_HOME 覆盖（测试和便携模式用）。
"""
from __future__ import annotations

import json
import logging
import os
import sys
from pathlib import Path

APP_NAME = "DailyBooks"
APP_DIR_NAME = "daily-books"


def data_home() -> Path:
    """返回数据目录（已创建）。"""
    override = os.environ.get("DAILY_BOOKS_HOME")
    if override:
        path = Path(override).expanduser()
    elif sys.platform == "win32":
        base = os.environ.get("APPDATA") or (Path.home() / "AppData" / "Roaming")
        path = Path(base) / APP_NAME
    elif sys.platform == "darwin":
        path = Path.home() / "Library" / "Application Support" / APP_NAME
    else:
        base = os.environ.get("XDG_DATA_HOME") or (Path.home() / ".local" / "share")
        path = Path(base) / APP_DIR_NAME
    path.mkdir(parents=True, exist_ok=True)
    return path


def db_path() -> Path:
    return data_home() / "daily-books.db"


def key_path() -> Path:
    return data_home() / "secret.key"


def _system_download_dir() -> Path:
    """系统「下载」目录：只读探测，不创建任何目录。"""
    if sys.platform == "win32":
        return Path.home() / "Downloads"
    if sys.platform == "darwin":
        return Path.home() / "Downloads"
    xdg = os.environ.get("XDG_DOWNLOAD_DIR")
    if xdg:
        return Path(xdg).expanduser()
    return Path.home() / "Downloads"


def _ensure_dir(path: Path) -> Path:
    """尽量把目录创建出来；失败（权限不足、Android 沙箱等）就退回兜底目录。"""
    try:
        path.mkdir(parents=True, exist_ok=True)
        return path
    except OSError:
        logging.getLogger(__name__).warning(
            "下载目录不可写，回退到 %s：%s", data_home() / "downloads", path
        )
        return _ensure_dir(data_home() / "downloads")


def download_dir() -> Path:
    """下载目录，三级回退：

    1. 后台设置里的 ``download_dir``（用户在页面填的绝对路径）
    2. 环境变量 ``DAILY_BOOKS_DOWNLOADS``
    3. 系统默认下载目录（Windows/macOS: ~/Downloads，Linux: $XDG_DOWNLOAD_DIR）

    目录不存在会自动创建；创建失败不抛异常，退回 ``data_home()/downloads``。
    """
    settings = load_settings()
    chosen = str(settings.get("download_dir") or "").strip()
    if not chosen:
        chosen = os.environ.get("DAILY_BOOKS_DOWNLOADS") or ""
    if not chosen:
        chosen = str(_system_download_dir())
    return _ensure_dir(Path(chosen).expanduser())


def static_dir() -> Path:
    return Path(__file__).resolve().parent / "static"


def harden(path: Path) -> None:
    """尽量把文件权限收到 600（Windows 上 chmod 基本无效，忽略即可）。"""
    try:
        os.chmod(path, 0o600)
    except OSError:
        pass


DEFAULTS: dict = {
    "book_count": 10,
    "zlib_base": "",           # 空 = 自动用 door 发现的最新入口
    "download_dir": "",        # 空 = 用系统默认（Windows/macOS/Linux 的下载目录）
    # 下载时优先挑哪种格式，从高到低。第一项就是"首选格式"。
    "format_priority": ["epub", "azw3", "mobi", "pdf", "fb2", "rtf", "docx", "txt"],
    "format_disabled": [],     # 后台关掉的格式，顺序仍保留但不再参与挑选
    "explore_ratio": 0.2,      # 留给非主力方向的坑位比例，避免书单总是同一类
    # 明确偏好的家族（如 ["webnovel"] 男频网文）：权重乘 2.2 且优先按这些方向搜索候选
    "preferred_families": [],
    # 点「不感兴趣」后是否立刻从候选池补一本上来。
    # 关掉后书单会变少，需要手动点「换一批」才补齐。
    "auto_refill": True,
    # 生成书单后在后台补齐豆瓣简介/高赞短评（热路径不等它）
    "content_auto_enrich": True,
    # 每次启动本地服务后：后台刷新 Z-Library 书库/下载历史并重算今日推荐
    "startup_sync": True,
    "theme": "warm",
    "llm_enabled": False,
    "llm_provider_id": "",
    "catalog_page_size": 24,
}


# 这些键是机密，绝不该出现在任何给前端的响应里。
SECRET_SETTING_KEYS = frozenset({"admin_password_hash", "session_secret"})


def load_settings() -> dict:
    """读 settings 表（数据库不可用时退回默认值）。不含任何机密键。"""
    try:
        from .db import get_setting

        merged = dict(DEFAULTS)
        stored = get_setting("app", {})
        if isinstance(stored, dict):
            merged.update(stored)
        for key in SECRET_SETTING_KEYS:
            merged.pop(key, None)
        return merged
    except Exception:
        return {k: v for k, v in DEFAULTS.items() if k not in SECRET_SETTING_KEYS}


def save_settings(values: dict) -> dict:
    """合并写入 settings；返回写入后的完整设置。"""
    from .db import set_setting

    merged = load_settings()
    merged.update({k: v for k, v in values.items() if k in DEFAULTS})
    set_setting("app", merged)
    return merged


def read_json(path: Path, fallback=None):
    try:
        return json.loads(path.read_text("utf-8"))
    except Exception:
        return fallback


def write_json(path: Path, data) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=1), "utf-8")
