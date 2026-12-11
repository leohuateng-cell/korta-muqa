@echo off
title KORTA-MUQA // Autonomous Causal Truth Engine
setlocal
set "BIN=%~dp0target\release\muqa-server.exe"
if not exist "%BIN%" set "BIN=%~dp0target\debug\muqa-server.exe"
if not exist "%BIN%" (
    echo [KORTA-MUQA] Binary not found. Run: cargo build --release -j 4 -p muqa-server
    pause
    exit /b 1
)
taskkill /F /IM muqa-server.exe >nul 2>&1
echo.
echo  ====================================================
echo   KORTA-MUQA // Autonomous Causal Truth Engine (Rust)
echo   URL:  http://127.0.0.1:7777  (0%% GPU, ~25 MB RAM)
echo   Stop: close this window at any time.
echo  ====================================================
echo.
if not "%MUQA_NO_BROWSER%"=="1" start "" /B powershell -NoProfile -WindowStyle Hidden -Command "Start-Sleep -Milliseconds 800; Start-Process 'http://127.0.0.1:7777'"
"%BIN%"
if errorlevel 1 (
    echo.
    echo [KORTA-MUQA] Server exited with error code %ERRORLEVEL%.
    pause
)
endlocal
