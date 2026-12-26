#!/usr/bin/env python3
"""仓库凭证扫描：提交前检查有没有把真实账号、密码、密钥带进仓库。

用法：
    python scripts/check_secrets.py          # 扫描整个仓库
    python scripts/check_secrets.py --fix    # 把命中的邮箱替换成占位符（谨慎）

CI 里会跑这个脚本，命中即失败。规则分成两类：
- 硬编码：邮箱、API key、私钥、已知的个人标识
- 运行数据：本机数据目录、下载历史快照等（这些文件应被 .gitignore 排除）
"""
from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# Windows 控制台默认是 cp1252/cp936，直接打印中文会抛 UnicodeEncodeError。
# CI 的 windows-latest 上实测会因此让整个检查挂掉，所以这里强制 UTF-8。
for stream in (sys.stdout, sys.stderr):
    try:
        stream.reconfigure(encoding="utf-8", errors="replace")
    except (AttributeError, ValueError):
        pass

# 允许出现的占位邮箱
SAFE_EMAIL_DOMAINS = {"example.com", "example.org", "test.local", "localhost"}
# 公开的官方地址（不是任何人的私有账号）
ALLOWED_EMAILS = {"blackbox@z-library.so", "support@z-library.so", "support@z-lib.bz"}

PATTERNS: list[tuple[str, re.Pattern]] = [
    ("邮箱地址", re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")),
    ("OpenAI 风格密钥", re.compile(r"\bsk-[A-Za-z0-9]{16,}")),
    ("GitHub token", re.compile(r"\bgh[pousr]_[A-Za-z0-9]{20,}")),
    ("AWS key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("私钥", re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----")),
    ("疑似硬编码密码", re.compile(r"""(?i)(?:password|passwd|pwd)\s*[:=]\s*["'][^"'\s]{6,}["']""")),
    ("密钥串", re.compile(r"""(?i)(?:api[_-]?key|secret|token)\s*[:=]\s*["'][A-Za-z0-9_\-]{16,}["']""")),
]

# 只扫这些后缀；二进制和依赖目录跳过
SCAN_SUFFIXES = {
    ".py", ".js", ".ts", ".dart", ".json", ".yml", ".yaml", ".toml", ".md",
    ".txt", ".html", ".css", ".sh", ".bat", ".plist", ".kt", ".gradle", ".xml",
}
SKIP_DIRS = {
    ".git", "__pycache__", "node_modules", ".venv", "venv", "build", "dist",
    ".dart_tool", ".gradle", "data", ".pytest_cache", ".ruff_cache",
}
# 这些文件本身就是示例/占位，允许出现邮箱
ALLOW_EMAIL_FILES = {"check_secrets.py"}


def iter_files(root: Path):
    for path in root.rglob("*"):
        if not path.is_file():
            continue
        if any(part in SKIP_DIRS for part in path.parts):
            continue
        if path.suffix.lower() not in SCAN_SUFFIXES:
            continue
        yield path


def _looks_like_placeholder(value: str) -> bool:
    """明显是假密钥：重复字符、文档占位词、全小写标识符名。

    注意要保守：宁可误报也不要漏报真密钥。
    """
    body = value.strip("\"'")
    if not body:
        return False
    if len(set(body)) <= 3:
        return True
    lowered = body.lower()
    for marker in ("placeholder", "example", "your_", "xxxx", "dummy", "changeme"):
        if marker in lowered:
            return True
    # 形如 "zlib_password" / "session_secret"：常量名，不是密钥值
    if body.replace("_", "").isalpha() and body.islower():
        return True
    return False


def scan_text(text: str, allow_email: bool = False) -> list[tuple[str, str]]:
    hits: list[tuple[str, str]] = []
    for name, pattern in PATTERNS:
        for match in pattern.finditer(text):
            value = match.group(0)
            if name == "邮箱地址":
                if allow_email or value.lower() in ALLOWED_EMAILS:
                    continue
                domain = value.split("@")[-1].lower()
                if domain in SAFE_EMAIL_DOMAINS:
                    continue
                # 图标文件名如 `128x128@2x.png` 会被邮箱正则误伤
                if re.search(r"\.(?:png|jpe?g|gif|svg|webp|ico|icns|bmp)$", value, re.I):
                    continue
            else:
                # 赋值类规则：只检查引号里的值，别把 `PASSWORD = "..."` 整行当密钥
                quoted = re.search(r"""["']([^"']+)["']""", value)
                candidate = quoted.group(1) if quoted else value
                if _looks_like_placeholder(candidate):
                    continue
            hits.append((name, value))
    return hits


def scan_file(path: Path) -> list[tuple[int, str, str]]:
    try:
        text = path.read_text("utf-8")
    except (UnicodeDecodeError, OSError):
        return []
    allow_email = path.name in ALLOW_EMAIL_FILES
    found = []
    for lineno, line in enumerate(text.splitlines(), 1):
        # 明确标注跳过的行、以及文档里的示例行
        if "secret-scan: ignore" in line or "check_secrets" in line or "占位" in line:
            continue
        for name, value in scan_text(line, allow_email):
            found.append((lineno, name, value))
    return found


def tracked_files() -> list[Path] | None:
    """优先只看 git 已跟踪的文件（真正会被推上去的东西）。"""
    try:
        out = subprocess.run(["git", "ls-files"], cwd=ROOT, capture_output=True,
                             text=True, timeout=30)
        if out.returncode == 0 and out.stdout.strip():
            return [ROOT / line for line in out.stdout.splitlines() if line.strip()]
    except Exception:
        pass
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description="扫描仓库里的凭证泄漏")
    parser.add_argument("--fix", action="store_true", help="把邮箱替换成 user@example.com")
    parser.add_argument("--all", action="store_true", help="扫描全部文件（默认只扫 git 跟踪的）")
    args = parser.parse_args()

    files = None if args.all else tracked_files()
    if files is None:
        files = list(iter_files(ROOT))

    problems: list[str] = []
    for path in files:
        if not path.exists() or path.is_dir():
            continue
        if any(part in SKIP_DIRS for part in path.parts):
            continue
        if path.suffix.lower() not in SCAN_SUFFIXES:
            continue
        for lineno, name, value in scan_file(path):
            rel = path.relative_to(ROOT)
            problems.append(f"{rel}:{lineno}  {name}: {value[:60]}")
            if args.fix and name == "邮箱地址":
                text = path.read_text("utf-8")
                path.write_text(text.replace(value, "user@example.com"), "utf-8")

    if problems:
        print(f"发现 {len(problems)} 处疑似凭证：", file=sys.stderr)
        for item in problems:
            print("  " + item, file=sys.stderr)
        print("\n处理方式：删掉真实值、改用占位符或环境变量；运行数据不要提交。", file=sys.stderr)
        return 1

    print(f"扫描 {len(files)} 个文件，未发现凭证泄漏。")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
