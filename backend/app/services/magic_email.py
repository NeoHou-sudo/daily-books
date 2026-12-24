"""Magic Email：给 `blackbox@z-library.so` 发一封信，从回信里取出个人入口。

- 发信：`smtplib`；`use_ssl=True` 或端口 465 走 SMTP_SSL，其余（587 等）走 STARTTLS。
- 收信：`imaplib`；默认 993 走 SSL，143 走 STARTTLS；每 10 秒轮询一次。
- 命中后写 `door_state("mail_address")`，`zlib_door.discover()` 会优先用它。

账号字典约定（由 `api/mail.py` 从数据库解密后传入）：
`{"email", "smtp_host", "smtp_port", "imap_host", "imap_port", "use_ssl", "password"}`。
密码只在本进程内存里用，绝不写日志、不回传前端。
"""
from __future__ import annotations

import html
import imaplib
import re
import smtplib
import socket
import ssl
import time
import urllib.parse
from datetime import datetime
from email import message_from_bytes
from email.header import decode_header, make_header
from email.message import EmailMessage, Message
from email.utils import formatdate, make_msgid, parsedate_to_datetime, parseaddr

from ..db import set_door_state

TO_ADDRESS = "blackbox@z-library.so"
SUBJECT = "Z-Library access link"
BODY = "你好，请把 Z-Library 的访问入口发给我，谢谢。"
POLL_INTERVAL = 10           # 轮询收件箱的间隔（秒）
CONNECT_TIMEOUT = 20.0       # SMTP / IMAP 连接与登录超时（秒）
LOOKBACK = 300               # 回信时间允许比发信早 5 分钟（服务器时区 / 延迟）
MAX_MESSAGES = 30            # 每次轮询最多看最近多少封新邮件

_URL_RE = re.compile(r"https?://[^\s<>\"'）)】\]]+", re.IGNORECASE)
# 没有协议的裸域名：要求至少有一个点，避免把正文里的「Z-Library」这类词当成地址
_BARE_HOST_RE = re.compile(
    r"(?<![@\w.-])((?:[a-z0-9-]+\.)+[a-z]{2,}(?::\d+)?(?:/[^\s<>\"'）)】\]]*)?)",
    re.IGNORECASE,
)
_ENTRY_HINTS = ("z-lib", "z-library", "zlibrary", "zlib", "1lib")

# 异常类在导入时就取好，避免运行期再查模块属性
_SMTP_AUTH_ERROR = smtplib.SMTPAuthenticationError
_IMAP_ERROR = imaplib.IMAP4.error
_SMTP_DISCONNECTED = smtplib.SMTPServerDisconnected
_SMTP_ERROR = smtplib.SMTPException


# ------------------------------------------------------------------ 小工具


def _now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _safe_error(exc: BaseException) -> str:
    """异常转成给用户看的中文原因；绝不带出密码等凭据。"""
    if isinstance(exc, _SMTP_AUTH_ERROR):
        return "邮箱拒绝登录（SMTP），请检查邮箱地址、密码/授权码与 SMTP 服务器"
    if isinstance(exc, _IMAP_ERROR):
        return "邮箱拒绝登录或收信失败（IMAP），请检查邮箱地址、密码/授权码与 IMAP 服务器"
    if isinstance(exc, socket.gaierror):
        return "服务器地址解析失败，请检查 SMTP / IMAP 服务器域名"
    if isinstance(exc, ssl.SSLError):
        return "SSL 握手失败，请检查端口与加密方式（465 用 SSL，587 用 STARTTLS）是否匹配"
    if isinstance(exc, (TimeoutError, socket.timeout)):
        return "连接超时，请检查邮箱服务器地址与网络"
    if isinstance(exc, ConnectionRefusedError):
        return "连接被拒绝，服务器地址或端口可能不对"
    if isinstance(exc, (ConnectionResetError, ConnectionAbortedError, BrokenPipeError)):
        return "连接被服务器断开，请稍后重试"
    if isinstance(exc, _SMTP_DISCONNECTED):
        return "SMTP 服务器提前断开了连接"
    if isinstance(exc, _SMTP_ERROR):
        detail = getattr(exc, "smtp_error", None) or exc
        if isinstance(detail, (bytes, bytearray)):
            detail = bytes(detail).decode("utf-8", "replace")
        return f"SMTP 服务器返回错误：{str(detail).strip()[:120]}"
    if isinstance(exc, OSError) and exc.strerror:
        return f"网络错误：{exc.strerror}"
    text = str(exc).strip()
    if not text:
        return type(exc).__name__
    return text[:160]


def _ssl_context() -> ssl.SSLContext:
    return ssl.create_default_context()


def _close_quietly(closer) -> None:
    try:
        closer()
    except Exception:
        pass


# ------------------------------------------------------------------ 连接


def _smtp_connect(account: dict) -> smtplib.SMTP:
    """按 `use_ssl` 与端口选择 SMTP_SSL(465) 或 STARTTLS(587)。"""
    host = str(account.get("smtp_host") or "").strip()
    if not host:
        raise ValueError("没有填写 SMTP 服务器")
    port = int(account.get("smtp_port") or 465)
    use_ssl = bool(account.get("use_ssl", True))
    context = _ssl_context()
    if use_ssl or port == 465:
        return smtplib.SMTP_SSL(host, port, timeout=CONNECT_TIMEOUT, context=context)
    server = smtplib.SMTP(host, port, timeout=CONNECT_TIMEOUT)
    server.ehlo()
    server.starttls(context=context)
    server.ehlo()
    return server


def _imap_connect(account: dict) -> imaplib.IMAP4:
    """IMAP：默认 993 SSL，143 走 STARTTLS。"""
    host = str(account.get("imap_host") or "").strip()
    if not host:
        raise ValueError("没有填写 IMAP 服务器")
    port = int(account.get("imap_port") or 993)
    if port == 143:
        conn = imaplib.IMAP4(host, port, timeout=CONNECT_TIMEOUT)
        conn.starttls(ssl_context=_ssl_context())
        return conn
    return imaplib.IMAP4_SSL(host, port, ssl_context=_ssl_context(), timeout=CONNECT_TIMEOUT)


def _quit_smtp(server: smtplib.SMTP | None) -> None:
    if server is None:
        return
    _close_quietly(server.quit)


def _close_imap(conn: imaplib.IMAP4 | None) -> None:
    if conn is None:
        return
    try:
        conn.close()
    except Exception:
        pass
    _close_quietly(conn.logout)


# ------------------------------------------------------------------ 发信


def _build_message(email_addr: str) -> EmailMessage:
    message = EmailMessage()
    message["From"] = email_addr
    message["To"] = TO_ADDRESS
    message["Subject"] = SUBJECT
    message["Date"] = formatdate(localtime=True)
    message["Message-ID"] = make_msgid()
    message.set_content(BODY)
    return message


def _send_magic_email(account: dict, password: str) -> None:
    """发一封请求入口的纯文本邮件（收件人固定是 blackbox@z-library.so）。"""
    email_addr = str(account.get("email") or "").strip()
    if not email_addr:
        raise ValueError("没有填写发信邮箱")
    message = _build_message(email_addr)
    server = _smtp_connect(account)
    try:
        server.login(email_addr, password)
        server.send_message(message, from_addr=email_addr, to_addrs=[TO_ADDRESS])
    finally:
        _quit_smtp(server)


# ------------------------------------------------------------------ 收信


def _inbox_uids(conn: imaplib.IMAP4) -> list[int]:
    status, _data = conn.select("INBOX", readonly=True)
    if status != "OK":
        raise _IMAP_ERROR("打不开收件箱")
    status, rows = conn.uid("SEARCH", None, "ALL")
    if status != "OK" or not rows or not rows[0]:
        return []
    uids: list[int] = []
    for raw in rows[0].split():
        try:
            uids.append(int(raw))
        except (TypeError, ValueError):
            continue
    return uids


def _fetch_message(conn: imaplib.IMAP4, uid: int) -> Message | None:
    status, parts = conn.uid("FETCH", str(uid), "(BODY.PEEK[])")
    if status != "OK" or not parts:
        return None
    for part in parts:
        if isinstance(part, tuple) and len(part) >= 2 and isinstance(part[1], (bytes, bytearray)):
            return message_from_bytes(bytes(part[1]))
    return None


def _html_to_text(raw: str) -> str:
    """HTML 转成可读文本，顺手把 `href` 里的链接留下（入口常在链接里）。"""
    text = re.sub(r"(?is)<(script|style)[^>]*>.*?</\1>", " ", raw)
    text = re.sub(r"(?i)<a[^>]+href=[\"']([^\"']+)[\"'][^>]*>", r" \1 ", text)
    text = re.sub(r"(?i)<br\s*/?>|</p>|</div>|</tr>|</li>|</h[1-6]>", "\n", text)
    text = re.sub(r"(?s)<[^>]+>", " ", text)
    return html.unescape(text)


def _body_text(message: Message) -> str:
    """取正文：纯文本与 HTML 都收进来，HTML 先去标签。"""
    chunks: list[str] = []
    parts = message.walk() if message.is_multipart() else [message]
    for part in parts:
        if part.get_content_type() not in ("text/plain", "text/html"):
            continue
        try:
            payload = part.get_payload(decode=True) or b""
        except Exception:
            continue
        charset = part.get_content_charset() or "utf-8"
        try:
            text = payload.decode(charset, "replace")
        except LookupError:
            text = payload.decode("utf-8", "replace")
        if part.get_content_type() == "text/html":
            text = _html_to_text(text)
        chunks.append(text)
    return "\n".join(chunks)


def _decode_header(value: str) -> str:
    try:
        return str(make_header(decode_header(value)))
    except Exception:
        return value


def _looks_like_reply(from_addr: str, subject: str) -> bool:
    """发件人域名含 z-library（含 z-lib / zlibrary / 1lib）或主题含 entry / access。"""
    domain = (from_addr.rsplit("@", 1)[-1] or "").lower()
    if any(hint in domain for hint in _ENTRY_HINTS):
        return True
    lowered = subject.lower()
    return any(key in lowered for key in ("entry", "access", "z-library", "zlib"))


def _recent(message: Message, started: float) -> bool:
    """回信时间明显早于发信时间就跳过；时间读不出来时不拦。"""
    raw = str(message.get("Date") or "")
    if not raw:
        return True
    try:
        when = parsedate_to_datetime(raw)
    except (TypeError, ValueError):
        return True
    if when is None or when.tzinfo is None:
        return True
    return when.timestamp() >= started - LOOKBACK


def _extract_entry(text: str) -> str:
    """从正文里挑出 Z-Library 入口（优先 z-lib / zlibrary / 1lib 这类主机名）。"""
    if not text:
        return ""
    for raw in _URL_RE.findall(text):
        url = raw.rstrip(".,;:!?。，；：、）)】】\"'")
        host = (urllib.parse.urlsplit(url).hostname or "").lower()
        if host and any(hint in host for hint in _ENTRY_HINTS):
            return url
    for raw in _BARE_HOST_RE.findall(text):
        host = (urllib.parse.urlsplit("https://" + raw).hostname or "").lower()
        if host and any(hint in host for hint in _ENTRY_HINTS):
            return "https://" + raw.rstrip(".,;:!?。，；：、）)】\"'")
    return ""


def _find_entry(conn: imaplib.IMAP4, baseline: int, started: float) -> str:
    """在发信之后的新邮件里找入口地址，找不到返回空串。"""
    uids = [uid for uid in _inbox_uids(conn) if uid > baseline]
    for uid in uids[-MAX_MESSAGES:]:
        message = _fetch_message(conn, uid)
        if message is None:
            continue
        from_addr = parseaddr(str(message.get("From") or ""))[1]
        subject = _decode_header(str(message.get("Subject") or ""))
        if not _looks_like_reply(from_addr, subject):
            continue
        if not _recent(message, started):
            continue
        entry = _extract_entry(_body_text(message))
        if entry:
            return entry
    return ""


def _save_mail_address(address: str, email_addr: str) -> None:
    set_door_state(
        "mail_address",
        {"address": address, "email": email_addr, "received_at": _now_iso()},
    )


# ------------------------------------------------------------------ 对外接口


def send_and_wait(account: dict, wait_seconds: int = 180) -> dict:
    """发 Magic Email 并轮询回信，拿到入口地址。

    成功：`{"ok": True, "address", "elapsed", "message"}`；
    失败：`{"ok": False, "error", "address": "", "timeout": bool}`
    （`timeout=True` 表示只是等回信超时，路由层转 504）。
    """
    email_addr = str(account.get("email") or "").strip()
    password = str(account.get("password") or "")
    if not email_addr or not password:
        return {"ok": False, "error": "这个邮箱账号还没保存密码或授权码", "address": "", "timeout": False}
    try:
        wait = max(15, min(int(wait_seconds or 180), 600))
    except (TypeError, ValueError):
        wait = 180

    started = time.monotonic()
    conn: imaplib.IMAP4 | None = None
    try:
        conn = _imap_connect(account)
        conn.login(email_addr, password)
        baseline = max(_inbox_uids(conn) or [0])
        _send_magic_email(account, password)
    except Exception as exc:
        _close_imap(conn)
        return {
            "ok": False,
            "error": f"发送 Magic Email 失败：{_safe_error(exc)}",
            "address": "",
            "timeout": False,
        }

    deadline = started + wait
    last_error = ""
    try:
        while True:
            found = ""
            try:
                if conn is None:
                    conn = _imap_connect(account)
                    conn.login(email_addr, password)
                found = _find_entry(conn, baseline, started)
            except Exception as exc:
                last_error = _safe_error(exc)
                _close_imap(conn)
                conn = None
            if found:
                _save_mail_address(found, email_addr)
                return {
                    "ok": True,
                    "address": found,
                    "elapsed": round(time.monotonic() - started, 1),
                    "message": f"收到回信，入口已保存：{found}",
                    "timeout": False,
                }
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            time.sleep(min(POLL_INTERVAL, max(1.0, remaining)))
    finally:
        _close_imap(conn)

    error = f"等了 {wait} 秒还没收到入口回信"
    if last_error:
        error += f"（收信时出错：{last_error}）"
    error += "；Magic Email 一般要 3–5 分钟，可以稍后再点一次"
    return {"ok": False, "error": error, "address": "", "timeout": True}


def test_account(account: dict) -> dict:
    """真实连一次 SMTP 与 IMAP 登录，分别返回结果（不改任何数据）。"""
    email_addr = str(account.get("email") or "").strip()
    password = str(account.get("password") or "")
    result = {"ok": False, "smtp": False, "imap": False, "error": ""}
    if not email_addr or not password:
        result["error"] = "这个邮箱账号还没保存密码或授权码"
        return result

    errors: list[str] = []
    try:
        server = _smtp_connect(account)
        try:
            server.login(email_addr, password)
        finally:
            _quit_smtp(server)
        result["smtp"] = True
    except Exception as exc:
        errors.append(f"SMTP：{_safe_error(exc)}")

    try:
        conn = _imap_connect(account)
        try:
            conn.login(email_addr, password)
            conn.select("INBOX", readonly=True)
        finally:
            _close_imap(conn)
        result["imap"] = True
    except Exception as exc:
        errors.append(f"IMAP：{_safe_error(exc)}")

    result["ok"] = bool(result["smtp"] and result["imap"])
    if errors:
        result["error"] = "；".join(errors)
    return result
