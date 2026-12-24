#!/usr/bin/env bash
# 一键启动（macOS / Linux）
#   首次运行会自动建虚拟环境并装依赖；之后直接启动服务。
set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$(pwd)"
VENV="$ROOT/.venv"
PORT="${PORT:-8000}"

say() { printf '\033[1;33m%s\033[0m\n' "$*"; }
die() { printf '\033[1;31m%s\033[0m\n' "$*" >&2; exit 1; }

# ---- 找 Python ----
PY=""
for candidate in python3.12 python3.11 python3.10 python3; do
  if command -v "$candidate" >/dev/null 2>&1; then
    if "$candidate" -c 'import sys; sys.exit(0 if sys.version_info >= (3,10) else 1)' 2>/dev/null; then
      PY="$candidate"; break
    fi
  fi
done
[ -n "$PY" ] || die "找不到 Python 3.10+，请先安装：https://www.python.org/downloads/"

# ---- 虚拟环境 ----
if [ ! -d "$VENV" ]; then
  say "首次运行：创建虚拟环境…"
  "$PY" -m venv "$VENV"
fi
# shellcheck disable=SC1091
source "$VENV/bin/activate"

if [ ! -f "$VENV/.deps-ok" ]; then
  say "安装依赖…"
  python -m pip install --quiet --upgrade pip
  python -m pip install --quiet -e "$ROOT"
  touch "$VENV/.deps-ok"
fi

# ---- 浏览器内核（Playwright 需要） ----
if ! python - <<'PY' 2>/dev/null
import sys
from playwright.sync_api import sync_playwright
with sync_playwright() as p:
    b = p.chromium.launch(headless=True)
    b.close()
sys.exit(0)
PY
then
  say "安装浏览器内核（约 150MB，只需一次）…"
  python -m playwright install chromium || say "自动安装失败，可稍后在后台手动指定浏览器路径"
fi

say "启动服务：http://127.0.0.1:$PORT/admin"
exec python -m uvicorn app.main:app --host 127.0.0.1 --port "$PORT" --app-dir "$ROOT/backend"
