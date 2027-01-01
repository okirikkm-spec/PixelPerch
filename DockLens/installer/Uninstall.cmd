@echo off
if not exist "%ProgramFiles%\PixelPerch Dock Lens\DockLens.ps1" (
  echo Dock Lens is not installed. To remove PixelPerch, use Installed apps in Windows Settings.
  echo Dock Lens ne ustanovlen. PixelPerch udalyaetsya v parametrah Windows, Ustanovlennye prilozheniya.
  pause
  exit /b 1
)
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -ExecutionPolicy Bypass -File "%ProgramFiles%\PixelPerch Dock Lens\DockLens.ps1" -Action Uninstall
