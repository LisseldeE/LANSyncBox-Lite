@echo off
REM Copyright (c) 2026 Lisselde_E <Lisselde.E@outlook.com>.
REM Licensed under the GNU General Public License v3.0.
setlocal EnableDelayedExpansion
cd /d "%~dp0.."

REM Build LANSyncBox Lite Tauri executable.
REM Usage:
REM   build.bat          release build, pause when finished
REM   build.bat debug    debug build, pause when finished
REM   build.bat ci       release build, no pause

set "PROFILE=release"
set "CARGO_FLAGS=--release"
set "NO_PAUSE="

if /i "%~1"=="debug" (
  set "PROFILE=debug"
  set "CARGO_FLAGS="
)
if /i "%~1"=="ci" set "NO_PAUSE=1"

where cargo >nul 2>nul
if errorlevel 1 (
  echo [ERROR] cargo not found. Please install the Rust toolchain first.
  if not defined NO_PAUSE pause
  exit /b 1
)

echo Building LANSyncBox Lite (%PROFILE%) ...
cargo build -p lansyncbox-lite %CARGO_FLAGS%
if errorlevel 1 (
  echo [ERROR] Build failed.
  if not defined NO_PAUSE pause
  exit /b 1
)

set "EXE=target\%PROFILE%\LANSyncBoxLite.exe"
if not exist "%EXE%" (
  echo [ERROR] Output exe not found: %EXE%
  if not defined NO_PAUSE pause
  exit /b 1
)

if not exist "build\dist" mkdir "build\dist"
set "OUT=%~dp0dist\LANSyncBoxLite.exe"
copy /y "%EXE%" "build\dist\LANSyncBoxLite.exe" >nul
if errorlevel 1 (
  echo [ERROR] Failed to copy exe to build\dist ^(is LANSyncBoxLite.exe running?^).
  if not defined NO_PAUSE pause
  exit /b 1
)

echo.
echo Done. Exe saved to: !OUT!
if not defined NO_PAUSE pause
