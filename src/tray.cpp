#include "szu.hpp"

#include <windows.h>
#include <shellapi.h>
#include <windowsx.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <iterator>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <thread>
#include <type_traits>

namespace {
constexpr wchar_t app_name[] = L"SZU Net";
constexpr wchar_t window_class[] = L"SzuNetTrayWindow";
constexpr wchar_t run_key[] = L"Software\\Microsoft\\Windows\\CurrentVersion\\Run";
constexpr wchar_t run_value[] = L"SZUNetTray";
constexpr UINT tray_message = WM_APP + 1;
constexpr UINT work_finished = WM_APP + 2;
constexpr UINT show_running_status = WM_APP + 3;
constexpr UINT_PTR icon_timer = 1;
enum Command : UINT { show_status = 1, edit_config, reload_config, auto_start, exit_app };

std::wstring widen(std::string_view text) {
    if (text.empty()) return {};
    const auto length = static_cast<int>(text.size());
    const int count = MultiByteToWideChar(CP_UTF8, 0, text.data(), length, nullptr, 0);
    if (!count) return L"无法显示错误详情。";
    std::wstring result(static_cast<std::size_t>(count), L'\0');
    MultiByteToWideChar(CP_UTF8, 0, text.data(), length, result.data(), count);
    return result;
}

std::wstring quoted_path(const std::filesystem::path& path) {
    return L"\"" + path.native() + L"\"";
}

std::filesystem::path executable_path() {
    std::wstring path(32768, L'\0');
    const DWORD length = GetModuleFileNameW(nullptr, path.data(), static_cast<DWORD>(path.size()));
    if (!length || length >= path.size()) throw std::runtime_error("Cannot determine executable path.");
    path.resize(length);
    return path;
}

std::filesystem::path config_path(const std::filesystem::path& executable) {
    int count = 0;
    const std::unique_ptr<wchar_t*, decltype(&LocalFree)> args(CommandLineToArgvW(GetCommandLineW(), &count), LocalFree);
    if (args && count == 1) return executable.parent_path() / L"config.ini";
    if (args && count == 3 && std::wstring_view(args.get()[1]) == L"--config" && *args.get()[2]) {
        const std::filesystem::path path(args.get()[2]);
        if (path.has_filename()) return std::filesystem::absolute(path);
    }
    throw std::runtime_error("Usage: szu-net-tray.exe [--config PATH]");
}

std::optional<bool> startup_enabled() {
    DWORD size = 0;
    const auto status = RegGetValueW(HKEY_CURRENT_USER, run_key, run_value, RRF_RT_REG_SZ, nullptr, nullptr, &size);
    if (status == ERROR_SUCCESS) return size > sizeof(wchar_t);
    if (status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND) return false;
    return std::nullopt;
}

class Tray {
public:
    Tray(std::filesystem::path executable, std::filesystem::path config)
        : executable_(std::move(executable)), config_(std::move(config)) {}

    ~Tray() {
        stop_.store(true);
        if (window_ && IsWindow(window_)) DestroyWindow(window_);
        if (worker_.joinable()) worker_.join();
    }

    int run(HINSTANCE instance) {
        taskbar_created_ = RegisterWindowMessageW(L"TaskbarCreated");
        icon_.hIcon = static_cast<HICON>(LoadImageW(instance, MAKEINTRESOURCEW(101), IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_SHARED));
        if (!icon_.hIcon) throw std::runtime_error("Cannot load the tray icon.");

        WNDCLASSW window{};
        window.lpfnWndProc = window_proc;
        window.hInstance = instance;
        window.hIcon = icon_.hIcon;
        window.lpszClassName = window_class;
        if (!RegisterClassW(&window)) throw std::runtime_error("Cannot register the tray window.");
        window_ = CreateWindowExW(WS_EX_TOOLWINDOW, window_class, app_name, WS_POPUP,
            0, 0, 0, 0, nullptr, nullptr, instance, this);
        if (!window_) throw std::runtime_error("Cannot create the tray window.");

        icon_.cbSize = sizeof(icon_);
        icon_.hWnd = window_;
        icon_.uID = 1;
        icon_.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        icon_.uCallbackMessage = tray_message;
        std::copy(std::begin(app_name), std::end(app_name), icon_.szTip);
        add_icon();
        start_work();

        MSG message{};
        int status = 0;
        while ((status = GetMessageW(&message, nullptr, 0, 0)) > 0) {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        return status < 0 ? 1 : static_cast<int>(message.wParam);
    }

private:
    static LRESULT CALLBACK window_proc(HWND window, UINT message, WPARAM wparam, LPARAM lparam) {
        if (message == WM_NCCREATE) {
            const auto* params = reinterpret_cast<const CREATESTRUCTW*>(lparam);
            SetWindowLongPtrW(window, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(params->lpCreateParams));
            return DefWindowProcW(window, message, wparam, lparam);
        }
        auto* tray = reinterpret_cast<Tray*>(GetWindowLongPtrW(window, GWLP_USERDATA));
        if (tray && tray->window_) {
            try {
                if (tray->handle_message(message, wparam, lparam)) return 0;
            } catch (const std::exception& error) {
                MessageBoxW(window, widen(error.what()).c_str(), app_name, MB_OK | MB_ICONERROR);
                return 0;
            }
        }
        return DefWindowProcW(window, message, wparam, lparam);
    }

    bool handle_message(UINT message, WPARAM wparam, LPARAM lparam) {
        if (taskbar_created_ && message == taskbar_created_) {
            add_icon();
            return true;
        }
        switch (message) {
        case WM_TIMER:
            if (wparam != icon_timer) return false;
            add_icon();
            return true;
        case tray_message:
            if (LOWORD(lparam) == WM_CONTEXTMENU) show_menu(GET_X_LPARAM(wparam), GET_Y_LPARAM(wparam));
            else if (LOWORD(lparam) == NIN_SELECT || LOWORD(lparam) == NIN_KEYSELECT) display_status();
            return true;
        case work_finished:
            worker_.join();
            if (std::exchange(reload_requested_, false)) start_work();
            return true;
        case show_running_status:
            display_status();
            return true;
        case WM_DESTROY:
            stop_.store(true);
            Shell_NotifyIconW(NIM_DELETE, &icon_);
            PostQuitMessage(0);
            return true;
        default:
            return false;
        }
    }

    void add_icon() {
        if (Shell_NotifyIconW(NIM_ADD, &icon_) || Shell_NotifyIconW(NIM_MODIFY, &icon_)) {
            icon_.uVersion = NOTIFYICON_VERSION_4;
            Shell_NotifyIconW(NIM_SETVERSION, &icon_);
            KillTimer(window_, icon_timer);
        } else {
            SetTimer(window_, icon_timer, 2000, nullptr);
        }
    }

    void show_menu(int x, int y) {
        const std::unique_ptr<std::remove_pointer_t<HMENU>, decltype(&DestroyMenu)> menu(CreatePopupMenu(), DestroyMenu);
        if (!menu) throw std::runtime_error("Cannot create the tray menu.");
        const auto enabled = startup_enabled();
        const UINT startup_flags = !enabled ? MF_GRAYED : (*enabled ? MF_CHECKED : MF_UNCHECKED);
        AppendMenuW(menu.get(), MF_STRING, show_status, L"查看状态");
        AppendMenuW(menu.get(), MF_STRING, edit_config, L"编辑配置");
        AppendMenuW(menu.get(), MF_STRING, reload_config, L"重新运行");
        AppendMenuW(menu.get(), MF_STRING | startup_flags, auto_start, L"开机自启动");
        AppendMenuW(menu.get(), MF_SEPARATOR, 0, nullptr);
        AppendMenuW(menu.get(), MF_STRING, exit_app, L"退出");
        if (x == -1 && y == -1) {
            POINT cursor{};
            GetCursorPos(&cursor);
            x = cursor.x;
            y = cursor.y;
        }

        SetForegroundWindow(window_);
        const auto selected = TrackPopupMenu(menu.get(), TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, window_, nullptr);
        PostMessageW(window_, WM_NULL, 0, 0);
        switch (selected) {
        case show_status: display_status(); break;
        case edit_config: open_config(); break;
        case reload_config: request_reload(); break;
        case auto_start: toggle_startup(); break;
        case exit_app: DestroyWindow(window_); break;
        default: Shell_NotifyIconW(NIM_SETFOCUS, &icon_); break;
        }
    }

    void open_config() const {
        if (!std::filesystem::is_regular_file(config_)) {
            MessageBoxW(window_, (L"找不到配置文件：\n" + config_.native()).c_str(), app_name, MB_OK | MB_ICONERROR);
            return;
        }
        std::array<wchar_t, MAX_PATH> directory{};
        const auto length = GetSystemDirectoryW(directory.data(), static_cast<UINT>(directory.size()));
        if (!length || length >= directory.size()) throw std::runtime_error("Cannot find the Windows system directory.");
        const auto editor = std::filesystem::path(directory.data()) / L"notepad.exe";
        const auto args = quoted_path(config_);
        const auto result = ShellExecuteW(window_, L"open", editor.c_str(), args.c_str(), nullptr, SW_SHOWNORMAL);
        if (reinterpret_cast<INT_PTR>(result) <= 32)
            MessageBoxW(window_, L"无法在记事本中打开配置。", app_name, MB_OK | MB_ICONERROR);
    }

    void toggle_startup() const {
        const auto enabled = startup_enabled();
        if (!enabled) {
            MessageBoxW(window_, L"无法读取当前用户的自启动设置。", app_name, MB_OK | MB_ICONERROR);
            return;
        }
        LSTATUS status;
        if (*enabled) {
            status = RegDeleteKeyValueW(HKEY_CURRENT_USER, run_key, run_value);
            if (status == ERROR_FILE_NOT_FOUND) return;
        } else {
            auto command = quoted_path(executable_);
            if (config_ != executable_.parent_path() / L"config.ini") command += L" --config " + quoted_path(config_);
            if (command.size() >= MAX_PATH) {
                MessageBoxW(window_, L"程序或配置路径太长，无法添加自启动。", app_name, MB_OK | MB_ICONERROR);
                return;
            }
            const auto bytes = static_cast<DWORD>((command.size() + 1) * sizeof(wchar_t));
            status = RegSetKeyValueW(HKEY_CURRENT_USER, run_key, run_value, REG_SZ, command.c_str(), bytes);
        }
        if (status != ERROR_SUCCESS)
            MessageBoxW(window_, L"无法保存当前用户的自启动设置。", app_name, MB_OK | MB_ICONERROR);
    }

    void display_status() {
        if (displaying_status_) return;
        std::wstring text;
        {
            const std::lock_guard lock(status_mutex_);
            text = status_;
            if (!profile_status_[0].empty()) text += L"\n\n教学区  " + profile_status_[0];
            if (!profile_status_[1].empty()) text += L"\n\n宿舍区  " + profile_status_[1];
        }
        text += L"\n\n配置文件\n" + config_.native();
        displaying_status_ = true;
        MessageBoxW(window_, text.c_str(), L"SZU Net · 运行状态", MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
        displaying_status_ = false;
    }

    void set_status(std::wstring text) {
        const std::lock_guard lock(status_mutex_);
        status_ = std::move(text);
    }

    void request_reload() {
        if (worker_.joinable()) {
            reload_requested_ = true;
            stop_.store(true);
            set_status(L"正在停止当前操作并重新读取配置…");
        } else {
            start_work();
        }
    }

    void start_work() {
        stop_.store(false);
        {
            const std::lock_guard lock(status_mutex_);
            profile_status_ = {};
            status_ = L"正在读取配置…";
        }
        worker_ = std::thread([this] { run_work(); });
    }

    void run_work() {
        bool reading_config = false;
        try {
            const auto stopped = [this] { return stop_.load(); };
            reading_config = true;
            const auto profiles = szu::read_config(config_);
            reading_config = false;
            szu::CurlHttp http(stopped, profiles.front().user_agent);
            set_status(profiles.size() == 1 ? L"正在监控校园网。" : L"正在等待两区的认证结果…");
            const int result = szu::run_profiles(profiles, http, szu::RunMode::monitor, stopped,
                [this](szu::Profile profile, std::string_view message, bool error) {
                    const std::lock_guard lock(status_mutex_);
                    profile_status_[profile == szu::Profile::teaching ? 0 : 1] =
                        (error ? L"错误  " : L"") + widen(message);
                });
            if (stopped()) set_status(L"运行已停止。");
            else if (result == 0) set_status(L"认证完成，至少一个门户已接受请求。");
            else if (result == 1) set_status(L"本轮认证未成功。");
            else set_status(L"运行过程中发生本机错误。");
        } catch (const std::exception& error) {
            if (reading_config) {
                set_status(L"请先完成校园网配置。\n从托盘选择「编辑配置」，保存后点击「重新运行」。\n\n" +
                           widen(error.what()));
            } else {
                set_status(L"无法运行认证。\n" + widen(error.what()));
            }
        }
        PostMessageW(window_, work_finished, 0, 0);
    }

    const std::filesystem::path executable_;
    const std::filesystem::path config_;
    HWND window_ = nullptr;
    UINT taskbar_created_ = 0;
    NOTIFYICONDATAW icon_{};
    std::thread worker_;
    std::atomic<bool> stop_{false};
    bool reload_requested_ = false;
    bool displaying_status_ = false;
    std::mutex status_mutex_;
    std::wstring status_;
    std::array<std::wstring, 2> profile_status_;
};
} // namespace

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    try {
        const std::unique_ptr<void, decltype(&CloseHandle)> singleton(
            CreateMutexW(nullptr, FALSE, L"Local\\SzuNetCliTray"), CloseHandle);
        if (!singleton) throw std::runtime_error("Cannot create the tray instance lock.");
        if (GetLastError() == ERROR_ALREADY_EXISTS) {
            const HWND window = FindWindowW(window_class, nullptr);
            if (!window || !PostMessageW(window, show_running_status, 0, 0))
                MessageBoxW(nullptr, L"SZU Net 已在系统托盘中运行。", app_name, MB_OK | MB_ICONINFORMATION);
            return 0;
        }
        const auto executable = executable_path();
        return Tray(executable, config_path(executable)).run(instance);
    } catch (const std::exception& error) {
        MessageBoxW(nullptr, widen(error.what()).c_str(), app_name, MB_OK | MB_ICONERROR);
        return 1;
    }
}
