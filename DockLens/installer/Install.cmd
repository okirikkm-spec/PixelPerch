@echo off
if not exist "%~dp0files\Install.ps1" (
  echo Unpack the whole archive first, then open Install.cmd again.
  echo Snachala raspakuyte ves arhiv, potom otkroyte Install.cmd snova.
  pause
  exit /b 1
)
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%~dp0files\Install.ps1"
