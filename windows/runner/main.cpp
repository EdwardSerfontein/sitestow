#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <shellapi.h>
#include <windows.h>

#include <functional>
#include <string>

#include "flutter_window.h"
#include "utils.h"

// Identifies the WM_COPYDATA message that carries a second launch's arguments.
constexpr ULONG_PTR kOpenFilesMessage = 0x4C53;

// Sitestow runs once per data folder: a second launch (a link from Findstow, or the
// shortcut clicked again) hands its arguments to the open window, brings it forward
// and quits. A copy with its own data folder (SITESTOW_HOME) is a separate Sitestow.
static bool HandOverToRunningCopy() {
  std::wstring name = L"Local\\Sitestow.SingleInstance";
  wchar_t home[MAX_PATH];
  DWORD n = ::GetEnvironmentVariableW(L"SITESTOW_HOME", home, MAX_PATH);
  if (n > 0 && n < MAX_PATH) {
    name += L"." + std::to_wstring(std::hash<std::wstring>{}(std::wstring(home, n)));
  }
  ::CreateMutexW(nullptr, TRUE, name.c_str());
  if (::GetLastError() != ERROR_ALREADY_EXISTS) {
    return false;
  }
  HWND other = nullptr;
  for (int i = 0; i < 50 && !other; i++) {  // it may still be starting
    other = ::FindWindowW(L"FLUTTER_RUNNER_WIN32_WINDOW", L"Sitestow");
    if (!other) ::Sleep(100);
  }
  if (!other) {
    return false;
  }
  int argc = 0;
  wchar_t** argv = ::CommandLineToArgvW(::GetCommandLineW(), &argc);
  std::wstring files;
  for (int i = 1; argv && i < argc; i++) {
    files += argv[i];
    files += L"\n";
  }
  if (argv) ::LocalFree(argv);
  COPYDATASTRUCT data{};
  data.dwData = kOpenFilesMessage;
  data.cbData = static_cast<DWORD>((files.size() + 1) * sizeof(wchar_t));
  data.lpData = const_cast<wchar_t*>(files.c_str());
  DWORD_PTR result = 0;
  ::SendMessageTimeoutW(other, WM_COPYDATA, 0, reinterpret_cast<LPARAM>(&data),
                        SMTO_ABORTIFHUNG, 5000, &result);
  if (::IsIconic(other)) ::ShowWindow(other, SW_RESTORE);
  ::SetForegroundWindow(other);
  return true;
}

int APIENTRY wWinMain(_In_ HINSTANCE instance, _In_opt_ HINSTANCE prev,
                      _In_ wchar_t *command_line, _In_ int show_command) {
  if (HandOverToRunningCopy()) {
    return EXIT_SUCCESS;
  }

  // Attach to console when present (e.g., 'flutter run') or create a
  // new console when running with a debugger.
  if (!::AttachConsole(ATTACH_PARENT_PROCESS) && ::IsDebuggerPresent()) {
    CreateAndAttachConsole();
  }

  // Initialize COM, so that it is available for use in the library and/or
  // plugins.
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);

  flutter::DartProject project(L"data");

  std::vector<std::string> command_line_arguments =
      GetCommandLineArguments();

  project.set_dart_entrypoint_arguments(std::move(command_line_arguments));

  FlutterWindow window(project);
  Win32Window::Point origin(10, 10);
  Win32Window::Size size(1240, 800);
  if (!window.Create(L"Sitestow", origin, size)) {
    return EXIT_FAILURE;
  }
  window.SetQuitOnClose(true);

  ::MSG msg;
  while (::GetMessage(&msg, nullptr, 0, 0)) {
    ::TranslateMessage(&msg);
    ::DispatchMessage(&msg);
  }

  ::CoUninitialize();
  return EXIT_SUCCESS;
}
