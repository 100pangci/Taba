// 在独立的可写测试目录中分别用 -O2 -mconsole 和 -O2 -mwindows 构建 x64 原型。
// 直接键入程序名观察提示符；加一个参数时，还需按一次键。只记录类别、时间和数量。
#include <windows.h>
#include <stdio.h>

static const DWORD streams[] = {STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE};

static int valid(HANDLE h) { return h && h != INVALID_HANDLE_VALUE; }

static void sample(FILE *log, const char *stage) {
    DWORD ids[16], mode;
    HWND window = GetConsoleWindow();
    fprintf(log, "%llu %s peers=%lu window=%d foreground=%d", GetTickCount64(), stage,
            GetConsoleProcessList(ids, 16), window != NULL,
            window != NULL && window == GetForegroundWindow());
    for (int i = 0; i < 3; ++i) {
        HANDLE h = GetStdHandle(streams[i]);
        if (!valid(h)) fprintf(log, " missing");
        else fprintf(log, " %lu/%d", GetFileType(h), GetConsoleMode(h, &mode));
    }
    fputc('\n', log);
    fflush(log);
}

int main(int argc, char **argv) {
    (void)argv;
    HANDLE saved[3];
    FILE *log = fopen("timeline.log", "a");
    if (!log) return 1;
    sample(log, "start");
    for (int i = 0; i < 3; ++i) saved[i] = GetStdHandle(streams[i]);
    if (AttachConsole(ATTACH_PARENT_PROCESS)) {
        for (int i = 0; i < 3; ++i) {
            if (valid(saved[i])) SetStdHandle(streams[i], saved[i]);
            else if (!valid(GetStdHandle(streams[i]))) {
                HANDLE h = CreateFileW(i ? L"CONOUT$" : L"CONIN$", GENERIC_READ | GENERIC_WRITE,
                                       FILE_SHARE_READ | FILE_SHARE_WRITE, NULL, OPEN_EXISTING, 0, NULL);
                if (valid(h)) SetStdHandle(streams[i], h);
            }
        }
        sample(log, "attached");
    } else fprintf(log, "attach_error=%lu\n", GetLastError());
    Sleep(1800);
    DWORD n, mode;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), "delayed output\r\n", 16, &n, NULL);
    sample(log, "output");
    HANDLE in = GetStdHandle(STD_INPUT_HANDLE);
    if (argc > 1 && GetConsoleMode(in, &mode)) {
        INPUT_RECORD event;
        while (ReadConsoleInputW(in, &event, 1, &n) && n) {
            if (event.EventType == KEY_EVENT && event.Event.KeyEvent.bKeyDown) {
                sample(log, "key");
                break;
            }
        }
    }
    sample(log, "exit37");
    fclose(log);
    return 37;
}
