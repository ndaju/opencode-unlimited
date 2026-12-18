@echo off
cd /d "%~dp0"
title OpenCode Zen limit proxy
where bun >nul 2>nul
if %errorlevel%==0 (
  bun opencode-limit-proxy.mjs
) else (
  node opencode-limit-proxy.mjs
)
pause
