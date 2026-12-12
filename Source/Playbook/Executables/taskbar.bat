@echo off
SETLOCAL EnableExtensions

tasklist /fi "imagename eq explorer.exe" 2>nul | find /i "explorer.exe" >nul
if not errorlevel 1 taskkill /f /im explorer.exe >nul 2>&1
set "TaskbarPath=%AppData%\Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
if exist "%TaskbarPath%\Outlook.lnk" del /F /Q "%TaskbarPath%\Outlook.lnk"
if exist "%TaskbarPath%\Outlook (new).lnk" del /F /Q "%TaskbarPath%\Outlook (new).lnk"
REG DELETE "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband" /v Favorites /f >nul 2>&1
REG DELETE "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband" /v FavoritesResolve /f >nul 2>&1
REG DELETE "HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband" /v FavoritesChanges /f >nul 2>&1
start explorer.exe

start /b "" cmd /c del "%~f0"&exit /b
