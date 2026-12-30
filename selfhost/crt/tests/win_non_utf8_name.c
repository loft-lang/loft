/* Copyright (c) 2026 Jurjen Stellingwerff
 * SPDX-License-Identifier: LGPL-3.0-or-later
 *
 * Helper for `selfhost/tests/source_files_test.loft` on Windows:
 * creates `<scratch_dir>\n<0xD800>m\p.loft` (an unpaired UTF-16 surrogate
 * directory name on NTFS — not valid UTF-8, matching `name_that_is_not_text`),
 * invokes `<loft_exe> --interpret <bad_file>` inheriting stdout/stderr, removes
 * the temporary file and directory, and exits with `loft`'s exit code.
 */
#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <wchar.h>

static int to_wide(const char *s, wchar_t *out, int cap) {
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, s, -1, out, cap);
    if (n > 0) return n - 1;
    n = MultiByteToWideChar(CP_ACP, 0, s, -1, out, cap);
    return n > 0 ? n - 1 : -1;
}

int main(int argc, char **argv) {
    if (argc < 3) {
        fputs("usage: win_non_utf8_name <scratch_dir> <loft_exe>\n", stderr);
        return 99;
    }
    wchar_t dir_w[1024];
    wchar_t exe_w[1024];
    wchar_t bad_dir[1200];
    wchar_t bad_file[1280];
    wchar_t cmd[3072];

    int dlen = to_wide(argv[1], dir_w, 1024);
    int elen = to_wide(argv[2], exe_w, 1024);
    if (dlen <= 0 || elen <= 0) {
        return 98;
    }

    wmemcpy(bad_dir, dir_w, (size_t)dlen);
    size_t p = (size_t)dlen;
    if (p > 0 && bad_dir[p - 1] != L'\\' && bad_dir[p - 1] != L'/') {
        bad_dir[p++] = L'\\';
    }
    bad_dir[p++] = L'n';
    bad_dir[p++] = (wchar_t)0xD800;
    bad_dir[p++] = L'm';
    bad_dir[p] = L'\0';

    if (!CreateDirectoryW(bad_dir, NULL) && GetLastError() != ERROR_ALREADY_EXISTS) {
        return 97;
    }

    wmemcpy(bad_file, bad_dir, p);
    wcscpy(bad_file + p, L"\\p.loft");

    HANDLE hf = CreateFileW(
        bad_file, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (hf == INVALID_HANDLE_VALUE) {
        RemoveDirectoryW(bad_dir);
        return 96;
    }
    const char src[] = "fn main() { }\n";
    DWORD written = 0;
    WriteFile(hf, src, (DWORD)(sizeof(src) - 1), &written, NULL);
    CloseHandle(hf);

    size_t c = 0;
    cmd[c++] = L'"';
    wmemcpy(cmd + c, exe_w, (size_t)elen);
    c += (size_t)elen;
    const wchar_t mid[] = L"\" --interpret \"";
    size_t mlen = wcslen(mid);
    wmemcpy(cmd + c, mid, mlen);
    c += mlen;
    size_t flen = wcslen(bad_file);
    wmemcpy(cmd + c, bad_file, flen);
    c += flen;
    cmd[c++] = L'"';
    cmd[c] = L'\0';

    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    ZeroMemory(&si, sizeof(si));
    si.cb = sizeof(si);
    ZeroMemory(&pi, sizeof(pi));

    DWORD exit_code = 95;
    if (CreateProcessW(exe_w, cmd, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi)) {
        WaitForSingleObject(pi.hProcess, 60000);
        GetExitCodeProcess(pi.hProcess, &exit_code);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
    }

    DeleteFileW(bad_file);
    RemoveDirectoryW(bad_dir);
    return (int)exit_code;
}
#else
int main(void) { return 0; }
#endif
