@echo off
call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul
cl /nologo /std:c++17 /EHsc /MT /W4 /WX /D_WIN32_WINNT=0x0A00 hover_test.cpp Advapi32.lib User32.lib Gdi32.lib Dwmapi.lib Shell32.lib Ole32.lib Uuid.lib /link /SUBSYSTEM:CONSOLE
if errorlevel 1 exit /b 1
.\hover_test.exe
