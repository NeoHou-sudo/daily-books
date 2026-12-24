@echo off
REM 一键启动（Windows）
setlocal enabledelayedexpansion
cd /d "%~dp0.."
set ROOT=%CD%
set VENV=%ROOT%\.venv
if "%PORT%"=="" set PORT=8000

where python >nul 2>nul
if errorlevel 1 (
  echo [错误] 找不到 Python，请先安装 Python 3.10+ ^(https://www.python.org/downloads/^)
  echo        安装时务必勾选 "Add Python to PATH"
  pause
  exit /b 1
)

if not exist "%VENV%" (
  echo 首次运行：创建虚拟环境…
  python -m venv "%VENV%"
  if errorlevel 1 ( echo [错误] 创建虚拟环境失败 & pause & exit /b 1 )
)

call "%VENV%\Scripts\activate.bat"

if not exist "%VENV%\.deps-ok" (
  echo 安装依赖…
  python -m pip install --quiet --upgrade pip
  python -m pip install --quiet -e "%ROOT%"
  if errorlevel 1 ( echo [错误] 依赖安装失败 & pause & exit /b 1 )
  echo ok> "%VENV%\.deps-ok"
)

python -c "from playwright.sync_api import sync_playwright; p=sync_playwright().start(); b=p.chromium.launch(headless=True); b.close(); p.stop()" 2>nul
if errorlevel 1 (
  echo 安装浏览器内核（约 150MB，只需一次）…
  python -m playwright install chromium
)

echo 启动服务：http://127.0.0.1:%PORT%/admin
python -m uvicorn app.main:app --host 127.0.0.1 --port %PORT% --app-dir "%ROOT%\backend"
pause
