@echo off
chcp 65001 >nul
cd /d "%~dp0"
title PhoneLink
echo ====================================================
echo  PhoneLink 1.0  (phone camera for PC, free)
echo  OBS / WeChat: select "DroidCam Source 3" and
echo                "Microphone (DroidCam Virtual Audio)"
echo  Press Ctrl+C to stop.
echo ====================================================
echo.
phonelink.exe %*
pause
