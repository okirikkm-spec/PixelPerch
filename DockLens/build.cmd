@echo off
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
if errorlevel 1 exit /b 1
set "opts=/nologo /std:c++17 /EHsc /O2 /MT /W4 /WX /guard:cf /D_WIN32_WINNT=0x0A00"
set "libs=Advapi32.lib User32.lib Gdi32.lib Dwmapi.lib Shell32.lib Ole32.lib Uuid.lib /link /SUBSYSTEM:WINDOWS /DYNAMICBASE /NXCOMPAT /CETCOMPAT /guard:cf"
if /I "%1"=="test" (
 cl %opts% DockLens.cpp /Fe:Test.exe %libs%
 exit /b
)
if /I "%1"=="preview" (
 cl %opts% /DPREVIEW DockLens.cpp /Fe:Preview.exe %libs%
) else (
 cl %opts% DockLens.cpp /Fe:PixelPerchDockLens.exe %libs% /MANIFEST:EMBED /MANIFESTUAC:"level='asInvoker' uiAccess='true'"
)

