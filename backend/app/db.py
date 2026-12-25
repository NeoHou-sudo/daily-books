"""SQLite 存储层。

每次操作开一个短连接（WAL 模式），不共享连接对象，天然线程安全。
"""
from __future__ import annotations

import json
import sqlite3
import time
from contextlib import contextmanager
from pathlib import Path
from typing import Iterator

from . import config

SCHEMA = """
CREATE TABLE IF NOT EXISTS settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS secrets (
    name       TEXT PRIMARY KEY,
    value_enc  BLOB NOT NULL,
    updated_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS llm_providers (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    kind       TEXT NOT NULL DEFAULT 'openai',
    base_url   TEXT NOT NULL,
    model      TEXT NOT NULL,
    key_enc    BLOB,
    enabled    INTEGER NOT NULL DEFAULT 1,
    created_at REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS mail_accounts (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    name         TEXT NOT NULL,
    email        TEXT NOT NULL,
    smtp_host    TEXT NOT NULL,
    smtp_port    INTEGER NOT NULL DEFAULT 465,
    imap_host    TEXT NOT NULL,
    imap_port    INTEGER NOT NULL DEFAULT 993,
    password_enc BLOB,
    use_ssl      INTEGER NOT NULL DEFAULT 1,
    created_at   REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS downloads (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    job_id     TEXT NOT NULL DEFAULT '',
    title      TEXT NOT NULL,
    ok         INTEGER NOT NULL DEFAULT 0,
    file       TEXT NOT NULL DEFAULT '',
    ext        TEXT NOT NULL DEFAULT '',
    rating     REAL NOT NULL DEFAULT 0,
    size       INTEGER NOT NULL DEFAULT 0,
    error      TEXT NOT NULL DEFAULT '',
    created_at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_downloads_created ON downloads(created_at DESC);

CREATE TABLE IF NOT EXISTS booklists (
    day         TEXT PRIMARY KEY,
    count       INTEGER NOT NULL,
    payload     TEXT NOT NULL,
    created_at  REAL NOT NULL
);

CREATE TABLE IF NOT EXISTS door_state (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS catalog_books (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title      TEXT NOT NULL,
    author     TEXT NOT NULL DEFAULT '',
    category   TEXT NOT NULL DEFAULT '其他',
    year       TEXT NOT NULL DEFAULT '',
    publisher  TEXT NOT NULL DEFAULT '',
    language   TEXT NOT NULL DEFAULT '',
    extension  TEXT NOT NULL DEFAULT '',
    rating     REAL NOT NULL DEFAULT 0,
    filesize   TEXT NOT NULL DEFAULT '',
    book_id    TEXT NOT NULL DEFAULT '',
    origin     TEXT NOT NULL DEFAULT 'library',
    updated_at REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_catalog_category ON catalog_books(category);
CREATE INDEX IF NOT EXISTS idx_catalog_title ON catalog_books(title);

CREATE TABLE IF NOT EXISTS feedback (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    title_key  TEXT NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    verdict    TEXT NOT NULL,
    family     TEXT NOT NULL DEFAULT '',
    created_at REAL NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_feedback_key ON feedback(title_key);

CREATE TABLE IF NOT EXISTS tag_taste (
    tag_key    TEXT PRIMARY KEY,
    alpha      REAL NOT NULL DEFAULT 1.0,
    beta       REAL NOT NULL DEFAULT 1.0,
    updated_at REAL NOT NULL
);
"""


@contextmanager
def connect() -> Iterator[sqlite3.Connection]:
    path: Path = config.db_path()
    conn = sqlite3.connect(path, timeout=15)
    conn.row_factory = sqlite3.Row
    try:
        conn.execute("PRAGMA journal_mode=WAL")
        # NORMAL 在 WAL 下仍安全（掉电最多丢最后一个事务），写入快很多、磁盘 IO 更少
        conn.execute("PRAGMA synchronous=NORMAL")
        conn.execute("PRAGMA foreign_keys=ON")
        yield conn
        conn.commit()
    except Exception:
        conn.rollback()
        raise
    finally:
        conn.close()
    config.harden(path)


_initialised = False


def init_db() -> None:
    global _initialised
    if _initialised:
        return
    with connect() as conn:
        conn.executescript(SCHEMA)
    _initialised = True


# ------------------------------------------------------------------ settings


def get_setting(key: str, default=None):
    init_db()
    with connect() as conn:
        row = conn.execute("SELECT value FROM settings WHERE key = ?", (key,)).fetchone()
    if row is None:
        return default
    try:
        return json.loads(row["value"])
    except json.JSONDecodeError:
        return default


def set_setting(key: str, value) -> None:
    init_db()
    with connect() as conn:
        conn.execute(
            "INSERT INTO settings(key, value) VALUES(?, ?) "
            "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, json.dumps(value, ensure_ascii=False)),
        )


# ------------------------------------------------------------------ secrets


def set_secret(name: str, plaintext: str | None) -> None:
    from .security import encrypt

    init_db()
    with connect() as conn:
        if plaintext is None:
            conn.execute("DELETE FROM secrets WHERE name = ?", (name,))
            return
        conn.execute(
            "INSERT INTO secrets(name, value_enc, updated_at) VALUES(?, ?, ?) "
            "ON CONFLICT(name) DO UPDATE SET value_enc = excluded.value_enc, "
            "updated_at = excluded.updated_at",
            (name, encrypt(plaintext), time.time()),
        )


def get_secret(name: str) -> str | None:
    from .security import decrypt

    init_db()
    with connect() as conn:
        row = conn.execute("SELECT value_enc FROM secrets WHERE name = ?", (name,)).fetchone()
    if row is None or row["value_enc"] is None:
        return None
    return decrypt(bytes(row["value_enc"]))


def has_secret(name: str) -> bool:
    init_db()
    with connect() as conn:
        row = conn.execute("SELECT 1 FROM secrets WHERE name = ?", (name,)).fetchone()
    return row is not None


def delete_secret(name: str) -> None:
    init_db()
    with connect() as conn:
        conn.execute("DELETE FROM secrets WHERE name = ?", (name,))


# ------------------------------------------------------------------ door state


def set_door_state(key: str, value) -> None:
    init_db()
    with connect() as conn:
        conn.execute(
            "INSERT INTO door_state(key, value) VALUES(?, ?) "
            "ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, json.dumps(value, ensure_ascii=False)),
        )


def get_door_state(key: str, default=None):
    init_db()
    with connect() as conn:
        row = conn.execute("SELECT value FROM door_state WHERE key = ?", (key,)).fetchone()
    if row is None:
        return default
    try:
        return json.loads(row["value"])
    except json.JSONDecodeError:
        return default
