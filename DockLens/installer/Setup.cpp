// The whole installer as one file: lays Install.ps1 and what it needs in a new
// temporary folder, runs it in this window, and clears the folder away. It asks
// for nothing and decides nothing itself; Install.ps1 explains, asks and checks.
#define WIN32_LEAN_AND_MEAN
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <bcrypt.h>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace {
struct Part { int id; const wchar_t* name; };
constexpr Part parts[] = {
    {101, L"Install.ps1"}, {102, L"DockLens.ps1"},
    {103, L"PixelPerch-Setup.exe"}, {104, L"PixelPerchDockLens.exe"},
};

// Writes a part and keeps it open so that nobody can change or replace it
// while the installer runs. What is there then is compared once more.
HANDLE lay(const Part& part, const std::wstring& path) {
    HRSRC found = FindResourceW(nullptr, MAKEINTRESOURCEW(part.id), MAKEINTRESOURCEW(10)); // RT_RCDATA
    HGLOBAL loaded = found ? LoadResource(nullptr, found) : nullptr;
    const void* data = loaded ? LockResource(loaded) : nullptr;
    DWORD size = found ? SizeofResource(nullptr, found) : 0, done = 0;
    if (!data || !size) return nullptr;
    HANDLE file = CreateFileW(path.c_str(), GENERIC_WRITE, 0, nullptr, CREATE_NEW, FILE_ATTRIBUTE_NORMAL, nullptr);
    if (file == INVALID_HANDLE_VALUE) return nullptr;
    bool ok = WriteFile(file, data, size, &done, nullptr) && done == size;
    CloseHandle(file);
    if (!ok) return nullptr;
    // A virus scanner can hold a new file for a moment.
    for (int i = 0; i < 20; i++) {
        file = CreateFileW(path.c_str(), GENERIC_READ, FILE_SHARE_READ, nullptr, OPEN_EXISTING, 0, nullptr);
        if (file != INVALID_HANDLE_VALUE) break;
        Sleep(250);
    }
    if (file == INVALID_HANDLE_VALUE) return nullptr;
    std::vector<char> there(size + 1);
    if (ReadFile(file, there.data(), size + 1, &done, nullptr) && done == size && !memcmp(there.data(), data, size)) return file;
    CloseHandle(file);
    return nullptr;
}

std::wstring newFolder() {
    wchar_t temp[MAX_PATH + 1] = {};
    DWORD n = GetTempPathW(ARRAYSIZE(temp), temp);
    unsigned char random[16];
    if (!n || n > MAX_PATH || BCryptGenRandom(nullptr, random, sizeof random, BCRYPT_USE_SYSTEM_PREFERRED_RNG) != 0) return {};
    std::wstring dir = std::wstring(temp) + L"PixelPerch-WinTab-";
    for (unsigned char b : random) { dir += L"0123456789abcdef"[b >> 4]; dir += L"0123456789abcdef"[b & 15]; }
    return CreateDirectoryW(dir.c_str(), nullptr) ? dir : std::wstring();
}

void problem(const char* what) {
    printf("%s\nPress Enter. / Nazhmite Enter.\n", what);
    (void)getchar();
}

// Ctrl+C is Install.ps1's to answer. When the window is closed Windows ends it,
// and this process too once this returns: the folder is cleared away meanwhile.
BOOL WINAPI onConsole(DWORD event) {
    if (event != CTRL_C_EVENT && event != CTRL_BREAK_EVENT) Sleep(10000);
    return TRUE;
}

int run(const std::wstring& dir) {
    wchar_t sys[MAX_PATH] = {};
    if (!GetSystemDirectoryW(sys, ARRAYSIZE(sys))) return 1;
    std::wstring ps = std::wstring(sys) + L"\\WindowsPowerShell\\v1.0\\powershell.exe";
    std::wstring line = L"\"" + ps + L"\" -NoProfile -ExecutionPolicy Bypass -File \"" + dir + L"\\Install.ps1\"";
    // Not started in `dir`: PixelPerch would inherit that, and keep it in use.
    STARTUPINFOW start{};
    start.cb = sizeof start;
    PROCESS_INFORMATION child{};
    if (!CreateProcessW(ps.c_str(), line.data(), nullptr, nullptr, TRUE, 0, nullptr, sys, &start, &child)) return 1;
    WaitForSingleObject(child.hProcess, INFINITE);
    DWORD code = 1;
    GetExitCodeProcess(child.hProcess, &code);
    CloseHandle(child.hThread);
    CloseHandle(child.hProcess);
    return static_cast<int>(code);
}
}

int wmain() {
    // The downloads folder may hold anybody's DLLs.
    SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32);
    SetConsoleCtrlHandler(onConsole, TRUE);
    SetConsoleTitleW(L"PixelPerch + Win+Tab (unofficial)");
    std::wstring dir = newFolder();
    HANDLE held[ARRAYSIZE(parts)] = {};
    bool ok = !dir.empty();
    for (size_t i = 0; ok && i < ARRAYSIZE(parts); i++) ok = (held[i] = lay(parts[i], dir + L"\\" + parts[i].name)) != nullptr;
    int code = 1;
    if (ok) {
        ULONGLONG since = GetTickCount64();
        code = run(dir);
        // Install.ps1 waits for a key itself; this soon, it never started.
        if (code == 1 && GetTickCount64() - since < 3000)
            problem("The installer did not run: PowerShell scripts may be blocked on this PC.\nUstanovka ne zapustilas: vozmozhno, scenarii PowerShell zapreshcheny.");
    } else {
        problem("The files could not be unpacked. Is the disk full?\nNe udalos raspakovat fayly. Proverte mesto na diske.");
    }
    for (HANDLE h : held) if (h) CloseHandle(h);
    if (!dir.empty()) {
        for (const Part& p : parts) DeleteFileW((dir + L"\\" + p.name).c_str());
        // PixelPerch-Setup.exe makes an empty one beside itself.
        RemoveDirectoryW((dir + L"\\data").c_str());
        RemoveDirectoryW(dir.c_str());
    }
    return code;
}
