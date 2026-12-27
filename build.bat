@echo off
rem ============================================================================
rem  PhoneLink - one-shot build for the PC side
rem
rem    1. bump the version if any source changed (and sync the phone side)
rem    2. cargo build --release
rem    3. embed the PL icon into the exe  (cargo relinks and wipes the
rem       resource, so this MUST run after the build)
rem    4. verify the icon really landed in the binary
rem
rem  Usage:  build.bat            (normal build)
rem          build.bat --no-bump  (skip the version bump)
rem ============================================================================
setlocal enabledelayedexpansion
chcp 65001 >nul
cd /d "%~dp0"

set "RUST_DIR=%~dp0rust_dc"
set "PY=%~dp0python"
if exist "%USERPROFILE%\.cargo\bin\cargo.exe" set "PATH=%PATH%;%USERPROFILE%\.cargo\bin"
if not exist "%PY%" set "PY=python"

echo ====================================================
echo  PhoneLink build   %~dp0
echo ====================================================

rem --- 1. version ------------------------------------------------------------
if /i "%~1"=="--no-bump" (
  echo [1/4] version: skipped (--no-bump)
) else (
  echo [1/4] version: checking for changes...
  call "%PY%" "%~dp0bump_version.py"
  if errorlevel 1 (
    echo [1/4] version: FAILED - aborting
    exit /b 1
  )
)

rem --- 2. compile ------------------------------------------------------------
echo.
echo [2/4] compiling rust (release)...
pushd "%RUST_DIR%"
cargo build --release --offline
if errorlevel 1 (
  echo [2/4] compile FAILED
  popd
  exit /b 1
)
popd

set "EXE=%RUST_DIR%\target\release\phonelink.exe"
if not exist "%EXE%" (
  echo [2/4] exe not found: %EXE%
  exit /b 1
)

rem --- 3. embed the PL icon --------------------------------------------------
rem The linker rewrites the whole file, so an icon embedded by a previous run
rem is gone. Re-embed on every build.
echo.
echo [3/4] embedding PL icon...
pushd "%RUST_DIR%"
call "%PY%" set_pl_icon.py "target\release\phonelink.exe" "pl.ico"
if errorlevel 1 (
  echo [3/4] icon embed FAILED
  popd
  exit /b 1
)
popd

rem --- 4. verify + deploy ----------------------------------------------------
echo.
echo [4/4] verifying...
call "%PY%" "%~dp0verify_build.py" "%EXE%"
if errorlevel 1 (
  echo [4/4] verification FAILED
  exit /b 1
)

copy /y "%EXE%" "%RUST_DIR%\phonelink.exe" >nul
echo.
echo ====================================================
echo  BUILD OK
for /f "usebackq delims=" %%v in ("%~dp0VERSION") do echo  version: %%v
echo  exe    : %EXE%
echo  deploy : %RUST_DIR%\phonelink.exe
echo ====================================================
endlocal
