#include "DockLens.cpp"
#include <cassert>
#include <cstdio>
int main() {
    view = CreateWindowExW(0,L"STATIC",L"",WS_POPUP,0,0,610,54,nullptr,nullptr,GetModuleHandleW(nullptr),nullptr);
    assert(view);
    for (int i=0;i<38;i++){
        procedure(view, WM_MOUSEMOVE, 0, MAKELPARAM(100+i,20));
        Sleep(7);
        assert(!magnifierHeld && !zoom);
    }
    procedure(view, WM_MOUSEHOVER, 0, MAKELPARAM(130,20));
    assert(!magnifierHeld && !zoom);
    procedure(view, WM_MBUTTONDOWN, MK_MBUTTON, MAKELPARAM(130,20));
    assert(!magnifierHeld);
    procedure(view, WM_MBUTTONDOWN, MK_MBUTTON | MK_CONTROL, MAKELPARAM(130,20));
    assert(magnifierHeld);
    procedure(view, WM_MBUTTONUP, 0, MAKELPARAM(130,20));
    assert(!magnifierHeld);
    clear();
    std::wstring exe = installedExe();
    assert(exe.size() > 15 && exe.substr(exe.size() - 15) == L"\\pixelperch.exe");
    puts("PASS: hover, dwell, normal middle click, explicit zoom and release");
}
