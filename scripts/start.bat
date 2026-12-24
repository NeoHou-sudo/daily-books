@echo off
REM 一键启动（Windows）
REM 注意：批处理里 `if errorlevel 1 ( a & b )` 的 `&` 只是命令分隔符，
REM 不是逻辑与，括号后的命令会无条件执行。所以失败分支一律用 goto。
setlocal enabledelayedexpansion
cd /d "%~dp0.."
set ROOT=%CD%
set VENV=%ROOT%\.venv
if "%PORT%"=="" set PORT=8000

where python >nul 2>nul
if errorlevel 1 goto :no_python

if exist "%VENV%\Scripts\python.exe" goto :have_venv
echo 首次运行：创建虚拟环境…
python -m venv "%VENV%"
if errorlevel 1 goto :venv_fail
:have_venv

call "%VENV%\Scripts\activate.bat"

if exist "%VENV%\.deps-ok" goto :deps_ready
echo 安装依赖…
python -m pip install --quiet --upgrade pip
if errorlevel 1 goto :pip_fail
python -m pip install --quiet -e "%ROOT%"
if errorlevel 1 goto :pip_fail
echo ok> "%VENV%\.deps-ok"
:deps_ready

python -c "from playwright.sync_api import sync_playwright; p=sync_playwright().start(); b=p.chromium.launch(headless=True); b.close(); p.stop()" >nul 2>nul
if not errorlevel 1 goto :browser_ready
echo 安装浏览器内核（约 150MB，只需一次）…
python -m playwright install chromium
:browser_ready

echo 启动服务：http://127.0.0.1:%PORT%/admin
python -m uvicorn app.main:app --host 127.0.0.1 --port %PORT% --app-dir "%ROOT%\backend"
goto :eof

:no_python
echo [错误] 找不到 Python，请先安装 Python 3.10+ ^(https://www.python.org/downloads/^)
echo        安装时务必勾选 "Add Python to PATH"
pause
exit /b 1

:venv_fail
echo [错误] 创建虚拟环境失败
pause
exit /b 1

:pip_fail
echo [错误] 依赖安装失败
pause
exit /b 1
