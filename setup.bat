@echo off
rem PhoneKey setup: downloads adb and scrcpy into tools\ (see setup.ps1)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup.ps1" %*
if errorlevel 1 (echo. & echo Setup did not finish. & pause & exit /b 1)
pause
