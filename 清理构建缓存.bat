@echo off
chcp 65001 >nul 2>&1
title XianYu Music Core - Cache Clean

echo ============================================
echo   XianYu Music Core - Cache Clean
echo ============================================
echo.

:: Set PATH (Cargo)
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"

:: [1/2] Clean Rust build cache (target)
:: target\debug 各 profile/三元组产物：Core 是依赖链源头，各端
:: （Mobile/Desktop/Watch/Server）target 里另有各自的全量重编，本仓
:: cargo clean 只清自己这份
if exist "%~dp0target" (
    echo [1/2] Cleaning Rust build cache...
    cd /d "%~dp0"
    cargo clean
    cd /d "%~dp0"
) else (
    echo [1/2] No cargo target, skip
)
echo.

:: [2/2] Clean rust-analyzer scratch (target\tmp, flycheck*)
set "RA_CLEANED=0"
if exist "%~dp0target\tmp" (
    rmdir /s /q "%~dp0target\tmp"
    set "RA_CLEANED=1"
)
for /d %%D in ("%~dp0target\flycheck*") do (
    rmdir /s /q %%D
    set "RA_CLEANED=1"
)
if "%RA_CLEANED%"=="0" echo [2/2] No rust-analyzer scratch, skip
echo.

echo ============================================
echo   Cache cleaned! Run "cargo build" to rebuild.
echo ============================================
echo.
pause
