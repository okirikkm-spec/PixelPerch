@echo off
rem Started by make-zip.ps1, which lays the files to pack in dist.
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
cd /d "%~dp0..\.."
rc /nologo /fo dist\Setup.res DockLens\installer\Setup.rc || exit /b 1
cl /nologo /std:c++17 /EHsc /O2 /MT /W4 /WX /guard:cf /D_WIN32_WINNT=0x0A00 DockLens\installer\Setup.cpp dist\Setup.res Bcrypt.lib /Fo:dist\Setup.obj /Fe:dist\PixelPerch-WinTab-Setup.exe /link /SUBSYSTEM:CONSOLE /DYNAMICBASE /NXCOMPAT /CETCOMPAT /guard:cf /DEPENDENTLOADFLAG:0x800 /MANIFEST:EMBED "/MANIFESTUAC:level='asInvoker' uiAccess='false'"
