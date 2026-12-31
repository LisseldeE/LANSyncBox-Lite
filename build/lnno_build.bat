@echo off
REM Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
REM Licensed under the GNU General Public License v3.0.
title Build LANSyncBox Lite Setup
setlocal

cd /d "%~dp0"

REM Keep in sync with lite_core::APP_VERSION (R1.0.0.0 -> installer 1.0.0.0)
set "APPVER=1.0.0.0"
if not "%~2"=="" set "APPVER=%~2"
echo Version: %APPVER%

REM Locate Inno Setup compiler (ISCC.exe) - cover per-user and system installs.
set "ISCC="
for %%P in (
  "%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe"
  "%LOCALAPPDATA%\Programs\Inno Setup 5\ISCC.exe"
  "C:\Program Files (x86)\Inno Setup 6\ISCC.exe"
  "C:\Program Files\Inno Setup 6\ISCC.exe"
  "C:\Program Files (x86)\Inno Setup 5\ISCC.exe"
  "C:\Program Files\Inno Setup 5\ISCC.exe"
) do (
  if exist %%P set "ISCC=%%~fP"
)

if "%ISCC%"=="" (
  echo [ERROR] Inno Setup ISCC.exe not found.
  echo         If you installed it elsewhere, compile manually:
  echo         "path\to\ISCC.exe" lansyncbox_setup.iss
  if "%~1"=="" pause
  exit /b 1
)

echo Compiler: %ISCC%
echo Compiling lansyncbox_setup.iss ...
"%ISCC%" /Qp /DMyAppVersion=%APPVER% lansyncbox_setup.iss

if errorlevel 1 (
  echo [ERROR] Compilation failed.
  if "%~1"=="" pause
  exit /b 1
)

echo.
echo Done. Setup saved to: %~dp0dist
if "%~1"=="" pause