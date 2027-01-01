// PixelPerch Dock Lens. Display the dock in Task View. Zoom only on explicit
// Ctrl + middle button hold. DWM owns the pixels. No capture, plugins, command
// line, input hooks, settings files or generic message forwarding. From the
// registry it reads only where PixelPerch is installed.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <windowsx.h>
#include <dwmapi.h>
#include <shlobj.h>
#include <algorithm>
#include <string>

namespace {
constexpr wchar_t barClass[] = L"PixelPerchBar";
constexpr wchar_t viewClass[] = L"PixelPerchDockLens";
constexpr wchar_t zoomClass[] = L"PixelPerchDockZoom";
// PixelPerch's own menus and its tray, and their mirror above Task View.
constexpr wchar_t flyoutClass[] = L"PixelPerchFlyout";
constexpr wchar_t menuClass[] = L"PixelPerchDockMenu";
constexpr UINT dockClick = WM_APP + 73;
std::wstring expected;
HWND bar, view, zoom, flyout, menu;
HTHUMBNAIL mirror, loupe, menuMirror;
RECT bounds, menuBounds;
// The button that went down on the mirror, and where on the screen. Screen
// coordinates survive the dock changing its size under a held button.
UINT pressed = 0;
POINT pressedAt{};
HWND pressedOn;
bool magnifierHeld = false;
// Task View as last seen in front, and until when its mirror may outlive that.
HWND lastTask;
ULONGLONG lastFront = 0;
// When it opened. Its desktops slide in from the bottom edge, right through
// the dock's place: the mirror, which is above them, comes after that.
ULONGLONG openedAt = 0;
constexpr ULONGLONG settleMs = 270;
// Alt+Tab is the same window without desktops: nothing to wait for.
bool altTab = false;
// Look often for a moment after any window comes to the front.
ULONGLONG alertUntil = 0;
constexpr ULONGLONG lingerMs = 600;

bool isClass(HWND h, const wchar_t* name) {
    wchar_t cls[128] = {};
    return h && GetClassNameW(h, cls, ARRAYSIZE(cls)) && wcscmp(cls, name) == 0;
}

// A window of the installed PixelPerch.
bool isOurs(HWND h, const wchar_t* name) {
    if (!isClass(h, name)) return false;
    DWORD pid = 0;
    GetWindowThreadProcessId(h, &pid);
    auto proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!proc) return false;
    wchar_t path[1024] = {};
    DWORD size = ARRAYSIZE(path);
    bool ok = QueryFullProcessImageNameW(proc, 0, path, &size) &&
              _wcsicmp(expected.c_str(), path) == 0;
    CloseHandle(proc);
    return ok;
}

bool isDock(HWND h) { return isOurs(h, barClass); }

// Where this user's PixelPerch is: the folder its setup wrote down, or the
// usual one. Empty if Windows doesn't say.
std::wstring installedExe() {
    constexpr wchar_t exe[] = L"\\pixelperch.exe";
    wchar_t dir[1024] = {};
    DWORD size = sizeof dir;
    if (RegGetValueW(HKEY_CURRENT_USER, L"Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\PixelPerch",
                     L"InstallLocation", RRF_RT_REG_SZ, nullptr, dir, &size) == ERROR_SUCCESS &&
        iswalpha(dir[0]) && dir[1] == L':' && dir[2] == L'\\') {
        std::wstring path(dir);
        while (path.back() == L'\\') path.pop_back();
        path += exe;
        if (GetFileAttributesW(path.c_str()) != INVALID_FILE_ATTRIBUTES) return path;
    }
    PWSTR local = nullptr;
    std::wstring path;
    if (SUCCEEDED(SHGetKnownFolderPath(FOLDERID_LocalAppData, 0, nullptr, &local)))
        path = std::wstring(local) + L"\\Programs\\PixelPerch" + exe;
    CoTaskMemFree(local);
    return path;
}

bool visible(HWND h) {
    DWORD cloak = 1;
    return IsWindowVisible(h) &&
        SUCCEEDED(DwmGetWindowAttribute(h, DWMWA_CLOAKED, &cloak, sizeof cloak)) && !cloak;
}

HWND frontTaskView() {
#ifdef PREVIEW
    return GetShellWindow();
#else
    HWND h = GetForegroundWindow();
    if (!isClass(h, L"XamlExplorerHostIslandWindow") &&
        !isClass(h, L"MultitaskingViewFrame") && !isClass(h, L"TaskViewWnd")) return nullptr;
    DWORD pid = 0, shell = 0;
    DWORD tid = GetWindowThreadProcessId(h, &pid);
    GetWindowThreadProcessId(GetShellWindow(), &shell);
    if (!pid || pid != shell || !tid || !visible(h)) return nullptr;
    if (isClass(h, L"XamlExplorerHostIslandWindow")) {
        HANDLE thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, FALSE, tid);
        if (!thread) return nullptr;
        PWSTR name = nullptr;
        bool match = SUCCEEDED(GetThreadDescription(thread, &name)) && name &&
                     wcscmp(name, L"MultitaskingView") == 0;
        LocalFree(name);
        CloseHandle(thread);
        if (!match) return nullptr;
    }
    return h;
#endif
}

bool held(int key) { return GetAsyncKeyState(key) < 0; }

// A click gives the dock the front while Task View is still on screen. The
// mirror stays for that moment: it shows the dock and takes the next click.
HWND taskView() {
    ULONGLONG now = GetTickCount64();
    if (HWND h = frontTaskView()) {
        // Explorer may take the front away for an instant: still the same visit.
        if (!lastTask && now - lastFront > 250) {
            openedAt = now;
            altTab = held(VK_MENU) && !held(VK_LWIN) && !held(VK_RWIN);
        }
        lastTask = h;
        lastFront = now;
        return h;
    }
    if (lastTask && now - lastFront < lingerMs && isDock(GetForegroundWindow()) &&
        visible(lastTask)) return lastTask;
    lastTask = nullptr;
    return nullptr;
}

bool settled() {
    if (altTab) return true;
    BOOL animated = TRUE;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &animated, 0);
    return !animated || GetTickCount64() - openedAt >= settleMs;
}

// Only wakes the message loop, which then looks for Task View itself.
void CALLBACK frontChanged(HWINEVENTHOOK, DWORD, HWND, LONG, LONG, DWORD, DWORD) {
    alertUntil = GetTickCount64() + 400;
}

int width(const RECT& r) { return r.right - r.left; }
int height(const RECT& r) { return r.bottom - r.top; }

bool geometry(HWND dock, HWND task, RECT& r) {
    MONITORINFO m{};
    m.cbSize = sizeof m;
    RECT t{};
    if (!visible(dock) || !GetWindowRect(dock, &r) || !GetWindowRect(task, &t) ||
        !GetMonitorInfoW(MonitorFromWindow(dock, MONITOR_DEFAULTTONULL), &m)) return false;
    const RECT& screen = m.rcMonitor;
    int scale = MulDiv(100, static_cast<int>(GetDpiForWindow(dock)), 96);
    if (width(t) < width(screen)*9/10 || height(t) < height(screen)*4/5 ||
        width(r) < 40 || height(r) < 12 || height(r) > std::min(scale*2, height(screen)/5) ||
        r.left < screen.left || r.right > screen.right || r.bottom > screen.bottom ||
        r.bottom < screen.bottom - scale/2) return false;
#ifdef PREVIEW
    OffsetRect(&r, 0, -80);
#endif
    return true;
}

void clearMenu() {
    if (menuMirror) DwmUnregisterThumbnail(menuMirror);
    menuMirror = nullptr;
    if (menu) DestroyWindow(menu);
    menu = flyout = nullptr;
}

void clear() {
    clearMenu();
    pressed = 0;
    magnifierHeld = false;
    if (loupe) DwmUnregisterThumbnail(loupe);
    if (mirror) DwmUnregisterThumbnail(mirror);
    loupe = mirror = nullptr;
    if (zoom) DestroyWindow(zoom);
    if (view) DestroyWindow(view);
    view = zoom = bar = nullptr;
}

HWND surface(const wchar_t* name, HWND source, HTHUMBNAIL& thumb) {
    HWND h = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW |
        WS_EX_TOPMOST | WS_EX_NOACTIVATE | (name == zoomClass ? WS_EX_TRANSPARENT : 0),
        name, L"PixelPerch Dock Lens", WS_POPUP, 0, 0, 0, 0,
        nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
    if (!h) return nullptr;
    MARGINS all{-1,-1,-1,-1};
    DwmExtendFrameIntoClientArea(h, &all);
    DWORD noAnimation = TRUE;
    DwmSetWindowAttribute(h, DWMWA_TRANSITIONS_FORCEDISABLED, &noAnimation, sizeof noAnimation);
    if (FAILED(DwmRegisterThumbnail(h, source, &thumb))) {
        DestroyWindow(h);
        return nullptr;
    }
    return h;
}

bool display(HWND h, HTHUMBNAIL thumb, RECT region, RECT dest) {
    if (!h || !thumb) return false;
    DWM_THUMBNAIL_PROPERTIES p{};
    p.dwFlags = DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE | DWM_TNP_VISIBLE |
                DWM_TNP_OPACITY | DWM_TNP_SOURCECLIENTAREAONLY;
    p.rcDestination = {0, 0, width(dest), height(dest)};
    p.rcSource = region;
    p.opacity = 255;
    p.fVisible = TRUE;
    if (FAILED(DwmUpdateThumbnailProperties(thumb, &p))) return false;
    return !!SetWindowPos(h, HWND_TOPMOST, dest.left, dest.top, width(dest), height(dest),
                         SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

void stopMagnifying() {
    magnifierHeld = false;
    if (zoom && IsWindowVisible(zoom)) ShowWindow(zoom, SW_HIDE);
}

void magnify(POINT pt) {
    if (!PtInRect(&bounds, pt)) { stopMagnifying(); return; }
    if (!zoom) zoom = surface(zoomClass, bar, loupe);
    if (!zoom) return;
    int w = width(bounds), h = height(bounds);
    int span = std::min(w/2, h*3/2);
    int sx = std::clamp(int(pt.x - bounds.left) - span/2, 0, w - span);
    int dx = std::clamp(int(pt.x) - span, int(bounds.left), int(bounds.right) - 2*span);
    int bottom = bounds.top - 5;
    RECT box{dx,bottom-2*h,dx+2*span,bottom};
    if (!IsWindowVisible(zoom)) {
        HRGN clip = CreateRoundRectRgn(0,0,2*span+1,2*h+1,h/2,h/2);
        if (clip && !SetWindowRgn(zoom, clip, FALSE)) DeleteObject(clip);
    }
    display(zoom, loupe, {sx,0,sx+span,h}, box);
}

// A hand moves a little during a click. About a third of a button.
bool closeTo(POINT a, POINT b) {
    int slack = MulDiv(16, static_cast<int>(GetDpiForWindow(view)), 96);
    return abs(a.x-b.x) <= slack && abs(a.y-b.y) <= slack;
}

LRESULT CALLBACK procedure(HWND h, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == WM_MOUSEACTIVATE) return MA_NOACTIVATE;
    if (msg == WM_CLOSE) { PostQuitMessage(0); return 0; }
    if (h == view && msg == WM_MBUTTONDOWN && (wp & MK_CONTROL)) {
        magnifierHeld = true;
        return 0;
    }
    if (h == view && (msg == WM_CANCELMODE || msg == WM_CAPTURECHANGED ||
                      (msg == WM_MBUTTONUP && magnifierHeld))) {
        stopMagnifying();
        pressed = 0;
        return 0;
    }
    const bool onMenu = h == menu && menu;
    if ((h == view || onMenu) && (msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN || msg == WM_MBUTTONDOWN)) {
        pressed = msg;
        pressedOn = h;
        pressedAt = {GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
        ClientToScreen(h, &pressedAt);
        return 0;
    }
    if ((h == view || onMenu) && (msg == WM_LBUTTONUP || msg == WM_RBUTTONUP || msg == WM_MBUTTONUP)) {
        const UINT down = msg == WM_LBUTTONUP ? WM_LBUTTONDOWN
                        : msg == WM_RBUTTONUP ? WM_RBUTTONDOWN : WM_MBUTTONDOWN;
        const WPARAM button = msg == WM_LBUTTONUP ? 1 : msg == WM_RBUTTONUP ? 2 : 3;
        // Use the release position recorded by Windows. The pointer can
        // already be on its way to the next icon by the time we run.
        DWORD pos = GetMessagePos();
        POINT real{GET_X_LPARAM(pos), GET_Y_LPARAM(pos)};
        POINT told{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
        ClientToScreen(h, &told);
        const RECT& area = onMenu ? menuBounds : bounds;
        HWND target = onMenu ? flyout : bar;
        if (pressed == down && pressedOn == h && closeTo(pressedAt, real) &&
            real.x == told.x && real.y == told.y && PtInRect(&area, real)
            && taskView() && isOurs(target, onMenu ? flyoutClass : barClass)) {
            // The mirror received the last input. Hand the actual button
            // action and foreground permission to PixelPerch alone.
            DWORD pid = 0;
            GetWindowThreadProcessId(target, &pid);
            if (pid) {
                AllowSetForegroundWindow(pid);
                PostMessageW(target, dockClick, button,
                             MAKELPARAM(real.x - area.left, real.y - area.top));
            }
        }
        pressed = 0;
        return 0;
    }
    return DefWindowProcW(h, msg, wp, lp);
}

// The menu or tray PixelPerch has open on the dock's screen, if any. The
// newest is the topmost; one that is fading away stays until it is gone.
void followMenu() {
    MONITORINFO m{};
    m.cbSize = sizeof m;
    HWND found = nullptr;
    RECT r{};
    if (GetMonitorInfoW(MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST), &m)) {
        HWND h = nullptr;
        while ((h = FindWindowExW(nullptr, h, flyoutClass, nullptr))) {
            if (visible(h) && GetWindowRect(h, &r) && width(r) >= 16 && height(r) >= 16 &&
                r.left >= m.rcMonitor.left && r.top >= m.rcMonitor.top &&
                r.right <= m.rcMonitor.right && r.bottom <= m.rcMonitor.bottom &&
                (h == flyout || isOurs(h, flyoutClass))) { found = h; break; }
        }
    }
    if (!found) { clearMenu(); return; }
    if (found == flyout && IsWindow(menu) && EqualRect(&menuBounds, &r)) return;
    clearMenu();
    flyout = found;
    menuBounds = r;
    menu = surface(menuClass, flyout, menuMirror);
    if (!display(menu, menuMirror, {0,0,width(r),height(r)}, r)) clearMenu();
}

int tick() {
    HWND task = taskView();
    if (!task) {
        if (view) clear();
        return GetTickCount64() < alertUntil ? 15 : 125;
    }
    if (!view && !settled()) return 15;
    RECT r{};
    HWND dock = nullptr;
    while ((dock = FindWindowExW(nullptr, dock, barClass, nullptr))) {
        if (geometry(dock, task, r) && (dock == bar || isDock(dock))) break;
    }
    if (!dock) { clear(); return 60; }
    if (dock == bar && IsWindow(view) && !EqualRect(&bounds,&r)) {
        // The dock grew or shrank: the same mirror follows it, so a button
        // held down on it is not forgotten.
        stopMagnifying();
        bounds = r;
        if (!display(view,mirror,{0,0,width(r),height(r)},r)) { clear(); return 100; }
    } else if (dock != bar || !IsWindow(view)) {
        clear();
        bar = dock;
        bounds = r;
        view = surface(viewClass, bar, mirror);
        if (!display(view,mirror,{0,0,width(r),height(r)},r)) { clear(); return 100; }
    }
    followMenu();
    if (magnifierHeld) {
        POINT pt{};
        if ((GetKeyState(VK_MBUTTON) & 0x8000) && (GetKeyState(VK_CONTROL) & 0x8000)
            && GetCursorPos(&pt)) magnify(pt);
        else stopMagnifying();
    }
    return magnifierHeld ? 16 : menu ? 20 : 33;
}
}

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    expected = installedExe();
    if (expected.empty()) return 1;
    HANDLE single = CreateMutexW(nullptr, FALSE, L"Local\\PixelPerch.DockLens.V1");
    if (!single || GetLastError() == ERROR_ALREADY_EXISTS) return 2;
    WNDCLASSW cls{};
    cls.hInstance = instance;
    cls.lpfnWndProc = procedure;
    cls.hCursor = LoadCursorW(nullptr, IDC_ARROW);
    cls.lpszClassName = viewClass;
    if (!RegisterClassW(&cls)) return 3;
    cls.lpszClassName = zoomClass;
    if (!RegisterClassW(&cls)) return 4;
    cls.lpszClassName = menuClass;
    if (!RegisterClassW(&cls)) return 5;
    // Without it the slower look in tick() still finds Task View.
    HWINEVENTHOOK front = SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND,
        nullptr, frontChanged, 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
    auto seen = GetTickCount64();
    bool done = false;
    while (!done) {
        if (FindWindowW(barClass, nullptr)) seen = GetTickCount64();
        else if (GetTickCount64() - seen >= 2000) break;
        int ms = tick();
        MsgWaitForMultipleObjectsEx(0,nullptr,ms,QS_ALLINPUT,MWMO_INPUTAVAILABLE);
        MSG msg{};
        while (PeekMessageW(&msg,nullptr,0,0,PM_REMOVE)) {
            if (msg.message == WM_QUIT) { done = true; break; }
            DispatchMessageW(&msg);
        }
    }
    clear();
    if (front) UnhookWinEvent(front);
    CloseHandle(single);
    return 0;
}
