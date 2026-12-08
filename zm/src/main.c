/* zm.exe = 콘솔 서브시스템 실행기, 옆의 ZipMania.exe 를 같은 인자로 띄우고 끝날 때까지 기다린 뒤 종료 코드 전달
 * ZipMania.exe 는 GUI 서브시스템이라 cmd 가 기다리지 않음 → 이 실행기가 그 자리를 메움
 * 인자 없음 = --help, ZIPMANIA_CONSOLE_HOST=1 로 자식이 Enter 주입을 건너뜀, 인자는 명령줄 원문 그대로 (D3.18, D3.38) */

#include <windows.h>

static void say(const wchar_t *a, const wchar_t *b)
{
    HANDLE h = GetStdHandle(STD_ERROR_HANDLE);
    DWORD n;
    char buf[2048];
    wchar_t w[1024];
    lstrcpynW(w, a, 1024);
    if (b) {
        int k = lstrlenW(w);
        lstrcpynW(w + k, b, 1024 - k);
    }
    int len = WideCharToMultiByte(CP_UTF8, 0, w, -1, buf, sizeof buf - 2, NULL, NULL);
    if (len <= 0)
        return;
    buf[len - 1] = '\r';
    buf[len] = '\n';
    WriteFile(h, buf, (DWORD)len + 1, &n, NULL);
}

/* 명령줄에서 argv[0] 뒤 = CommandLineToArgvW 의 첫 토큰 규칙 */
static const wchar_t *skip_argv0(const wchar_t *p)
{
    if (*p == L'"') {
        for (p++; *p && *p != L'"'; p++)
            ;
        if (*p)
            p++;
    } else {
        while (*p && *p != L' ' && *p != L'\t')
            p++;
    }
    while (*p == L' ' || *p == L'\t')
        p++;
    return p;
}

/* 자식에게 물려줄 표준 핸들 사본, 없으면 NULL */
static HANDLE inherit(DWORD which)
{
    HANDLE h = GetStdHandle(which), d = NULL;
    if (h == NULL || h == INVALID_HANDLE_VALUE)
        return NULL;
    if (!DuplicateHandle(GetCurrentProcess(), h, GetCurrentProcess(), &d, 0, TRUE, DUPLICATE_SAME_ACCESS))
        return NULL;
    return d;
}

int wmain(void)
{
    wchar_t exe[MAX_PATH + 16];
    DWORD n = GetModuleFileNameW(NULL, exe, MAX_PATH);
    if (n == 0 || n >= MAX_PATH) {
        say(L"zm: ZipMania.exe not found next to zm.exe", NULL);
        return 2;
    }
    wchar_t *slash = exe + n;
    while (slash > exe && slash[-1] != L'\\' && slash[-1] != L'/')
        slash--;
    lstrcpyW(slash, L"ZipMania.exe");
    DWORD attr = GetFileAttributesW(exe);
    if (attr == INVALID_FILE_ATTRIBUTES || (attr & FILE_ATTRIBUTE_DIRECTORY)) {
        say(L"zm: ZipMania.exe not found next to zm.exe", NULL);
        return 2;
    }

    const wchar_t *rest = skip_argv0(GetCommandLineW());
    if (!*rest)
        rest = L"--help";
    int len = lstrlenW(exe) + lstrlenW(rest) + 4;
    wchar_t *cmd = HeapAlloc(GetProcessHeap(), 0, (SIZE_T)len * sizeof(wchar_t));
    if (!cmd)
        return 2;
    cmd[0] = L'"';
    lstrcpyW(cmd + 1, exe);
    lstrcatW(cmd, L"\" ");
    lstrcatW(cmd, rest);

    SetEnvironmentVariableW(L"ZIPMANIA_CONSOLE_HOST", L"1");

    STARTUPINFOW si = {0};
    PROCESS_INFORMATION pi = {0};
    si.cb = sizeof si;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = inherit(STD_INPUT_HANDLE);
    si.hStdOutput = inherit(STD_OUTPUT_HANDLE);
    si.hStdError = inherit(STD_ERROR_HANDLE);
    if (!CreateProcessW(exe, cmd, NULL, NULL, TRUE, CREATE_UNICODE_ENVIRONMENT, NULL, NULL, &si, &pi)) {
        wchar_t code[16];
        wsprintfW(code, L" (os error %lu)", GetLastError());
        say(L"zm: cannot start ZipMania.exe", code);
        return 2;
    }
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD rc = 2;
    if (!GetExitCodeProcess(pi.hProcess, &rc))
        rc = 2;
    return (int)rc;
}
