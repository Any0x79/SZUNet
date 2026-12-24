#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(not(windows))]
fn main() {
    eprintln!("Tray requires Windows. Use szu-net instead.")
}
#[cfg(windows)]
fn main() {
    tray::start()
}
#[cfg(windows)]
mod tray {
    use std::{
        mem::zeroed,
        path::PathBuf,
        ptr::{null, null_mut},
        sync::{
            atomic::{AtomicBool, AtomicU32, Ordering},
            Mutex, OnceLock,
        },
        thread::{self, JoinHandle},
    };
    use szu_net::{config, run, Mode};
    use windows_sys::{
        core::w,
        Win32::{
            Foundation::*,
            System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
            UI::{Shell::*, WindowsAndMessaging::*},
        },
    };
    use winreg::{enums::*, RegKey};
    const CALLBACK: u32 = WM_APP + 1;
    const STATUS: u32 = WM_APP + 3;
    const CLASS: *const u16 = w!("SzuNetTrayWindow");
    const TITLE: *const u16 = w!("SZU Net");
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    static STOP: AtomicBool = AtomicBool::new(false);
    static CREATED: AtomicU32 = AtomicU32::new(0);
    static WORKER: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);
    static TEXT: Mutex<[String; 2]> = Mutex::new([String::new(), String::new()]);
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn path() -> &'static PathBuf {
        PATH.get().unwrap()
    }
    type Stamp = Option<(std::time::SystemTime, u64)>;
    static WATCH: Mutex<(Stamp, bool)> = Mutex::new((None, false));
    fn stamp() -> Stamp {
        let m = std::fs::metadata(path()).ok()?;
        Some((m.modified().ok()?, m.len()))
    }
    fn changed() -> bool {
        let mut watch = WATCH.lock().unwrap();
        let now = stamp();
        if watch.0 != now {
            *watch = (now, true);
            return false;
        }
        std::mem::take(&mut watch.1)
    }
    fn launch() {
        STOP.store(false, Ordering::Release);
        *TEXT.lock().unwrap() = ["正在读取配置…".into(), String::new()];
        *WORKER.lock().unwrap() = Some(thread::spawn(|| {
            let result = config::load(path(), None, None);
            // Ignore the password encryption write performed during loading.
            *WATCH.lock().unwrap() = (stamp(), false);
            match result {
                Ok(configs) => {
                    *TEXT.lock().unwrap() = ["正在检测校园网…".into(), String::new()];
                    run(&configs, Mode::Monitor, &STOP, |kind, msg| {
                        let mut text = TEXT.lock().unwrap();
                        if text[0] == "正在检测校园网…" {
                            text[0].clear()
                        }
                        let (i, label) = if kind == "auto" {
                            (0, "自动模式")
                        } else if kind == "dorm" {
                            (1, "宿舍区")
                        } else {
                            (0, "教学区")
                        };
                        text[i] = format!("{label}  {}", szu_net::status_zh(msg));
                    });
                }
                Err(e) => {
                    TEXT.lock().unwrap()[0] = format!("配置错误：{e}\n保存配置后将自动重新运行。")
                }
            }
        }));
    }
    fn startup(toggle: bool) -> std::io::Result<bool> {
        let root = RegKey::predef(HKEY_CURRENT_USER);
        let (k, _) = root.create_subkey(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
        let name = "SZUNetTray";
        let enabled = match k.get_value::<String, _>(name) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if toggle {
            if enabled {
                k.delete_value(name)?
            } else {
                let exe = std::env::current_exe()?;
                let mut cmd = format!("\"{}\"", exe.display());
                if path() != &exe.with_file_name("config.ini") {
                    cmd.push_str(&format!(" --config \"{}\"", path().display()));
                }
                if cmd.encode_utf16().count() >= 260 {
                    return Err(std::io::Error::other("path too long"));
                }
                k.set_value(name, &cmd)?;
            }
        }
        Ok(enabled)
    }
    unsafe fn icon(hwnd: HWND, op: u32) -> bool {
        let mut d: NOTIFYICONDATAW = zeroed();
        d.cbSize = std::mem::size_of_val(&d) as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = LoadIconW(GetModuleHandleW(null()), 101usize as _);
        if d.hIcon.is_null() {
            d.hIcon = LoadIconW(null_mut(), IDI_APPLICATION)
        }
        let tip = wide("SZU Net · 校园网助手");
        d.szTip[..tip.len()].copy_from_slice(&tip);
        Shell_NotifyIconW(op, &d) != 0
    }
    fn status_body() -> Vec<u16> {
        let s = TEXT.lock().unwrap().join("\n");
        wide(&format!(
            "{:<40}\n\n配置文件\n{}",
            s.trim(),
            path().display()
        ))
    }
    unsafe fn show(h: HWND) {
        let body = status_body();
        SetTimer(h, 4, 500, None);
        MessageBoxW(
            h,
            body.as_ptr(),
            w!("SZU Net · 运行状态"),
            MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND,
        );
        KillTimer(h, 4);
    }
    unsafe fn menu(h: HWND) {
        let m = CreatePopupMenu();
        if m.is_null() {
            return;
        }
        let flags = match startup(false) {
            Ok(true) => MF_CHECKED,
            Ok(false) => 0,
            Err(_) => MF_GRAYED,
        };
        for (i, s) in ["编辑配置", "重新运行", "开机自启动", "退出"]
            .iter()
            .enumerate()
        {
            AppendMenuW(
                m,
                MF_STRING | if i == 2 { flags } else { 0 },
                i + 2,
                wide(s).as_ptr(),
            );
        }
        let mut pt = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(h);
        let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, h, null());
        DestroyMenu(m);
        PostMessageW(h, WM_NULL, 0, 0);
        match id {
            2 => {
                let editor = std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                    .join("System32/notepad.exe");
                if std::process::Command::new(editor)
                    .arg(path())
                    .spawn()
                    .is_err()
                {
                    MessageBoxW(h, w!("无法打开配置文件"), TITLE, MB_ICONERROR);
                }
            }
            3 => {
                STOP.store(true, Ordering::Release);
                SetTimer(h, 2, 200, None);
            }
            4 => {
                if startup(true).is_err() {
                    MessageBoxW(h, w!("无法更新开机自启动设置"), TITLE, MB_ICONERROR);
                }
            }
            5 => {
                DestroyWindow(h);
            }
            _ => {}
        }
    }
    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            CALLBACK => match l as u32 {
                WM_LBUTTONUP => show(h),
                WM_RBUTTONUP => menu(h),
                _ => {}
            },
            STATUS => show(h),
            WM_TIMER if w == 4 => {
                let dialog = FindWindowW(w!("#32770"), w!("SZU Net · 运行状态"));
                if !dialog.is_null() && GetWindow(dialog, GW_OWNER) == h {
                    SetDlgItemTextW(dialog, 65535, status_body().as_ptr());
                }
            }
            WM_TIMER if w == 3 => {
                if changed() {
                    STOP.store(true, Ordering::Release);
                    SetTimer(h, 2, 200, None);
                }
            }
            WM_TIMER if w == 2 => {
                let done = WORKER
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_none_or(|t| t.is_finished());
                if done {
                    KillTimer(h, 2);
                    launch()
                }
            }
            WM_TIMER if w == 1 => {
                if icon(h, NIM_ADD) {
                    KillTimer(h, 1);
                }
            }
            WM_DESTROY => {
                STOP.store(true, Ordering::Release);
                icon(h, NIM_DELETE);
                PostQuitMessage(0);
            }
            _ if msg != 0 && msg == CREATED.load(Ordering::Relaxed) => {
                if !icon(h, NIM_ADD) {
                    SetTimer(h, 1, 2000, None);
                }
            }
            _ => return DefWindowProcW(h, msg, w, l),
        }
        0
    }
    pub fn start() {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        let config = match args.as_slice() {
            [] => std::env::current_exe()
                .unwrap()
                .with_file_name("config.ini"),
            [flag, p] if flag == "--config" => match std::path::absolute(p) {
                Ok(p) => p,
                Err(_) => return,
            },
            _ => return,
        };
        serve(config, w!("Local\\SzuNetCliTray"));
    }
    #[test]
    fn tray_lifecycle() {
        // Isolated mutex and a non-existent directory; never use live credentials.
        let dir = std::env::temp_dir().join(format!("szu-tray-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mutex = wide(&format!("Local\\SzuTrayTest{}", std::process::id()));
        serve(dir.join("config.ini"), mutex.as_ptr());
        assert!(STOP.load(Ordering::Acquire));
        assert!(TEXT.lock().unwrap()[0].contains("配置错误"));
        std::fs::write(path(), "invalid").unwrap();
        assert!(!changed());
        assert!(changed());
        assert!(!changed());
        std::fs::remove_file(path()).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    fn serve(config: PathBuf, mutex_name: *const u16) {
        PATH.set(config).unwrap();
        // UI handles stay on the message-loop thread. The worker only shares status and cancellation.
        unsafe {
            let mutex = CreateMutexW(null(), 0, mutex_name);
            if mutex.is_null() {
                return;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let other = FindWindowW(CLASS, TITLE);
                if !other.is_null() {
                    PostMessageW(other, STATUS, 0, 0);
                }
                CloseHandle(mutex);
                return;
            }
            let instance = GetModuleHandleW(null());
            let mut wc: WNDCLASSW = zeroed();
            wc.lpfnWndProc = Some(proc);
            wc.hInstance = instance;
            wc.lpszClassName = CLASS;
            if RegisterClassW(&wc) == 0 {
                return;
            }
            CREATED.store(
                RegisterWindowMessageW(w!("TaskbarCreated")),
                Ordering::Relaxed,
            );
            let h = CreateWindowExW(
                0,
                CLASS,
                TITLE,
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if h.is_null() {
                return;
            }
            if !icon(h, NIM_ADD) {
                SetTimer(h, 1, 2000, None);
            }
            SetTimer(h, 3, 500, None);
            launch();
            #[cfg(test)]
            assert_ne!(PostMessageW(h, WM_CLOSE, 0, 0), 0);
            let mut msg = zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            STOP.store(true, Ordering::Release);
            if let Some(t) = WORKER.lock().unwrap().take() {
                let _ = t.join();
            }
            CloseHandle(mutex);
        }
    }
}
