#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
#[path = "tray/linux.rs"]
mod desktop;
#[cfg(all(target_os = "linux", feature = "linux-desktop"))]
fn main() {
    desktop::start()
}
#[cfg(not(any(windows, all(target_os = "linux", feature = "linux-desktop"))))]
fn main() {
    eprintln!("请使用 szu-net 命令行，或在 Linux 上用 --features linux-desktop 构建桌面版。");
    std::process::exit(2);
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
    mod panel;
    use szu_net::{config, run_observed, Mode};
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
        panel::reset();
        *WORKER.lock().unwrap() = Some(thread::spawn(|| {
            let result = config::load(path(), None, None);
            // Ignore the password encryption write performed during loading.
            *WATCH.lock().unwrap() = (stamp(), false);
            match result {
                Ok(configs) => {
                    let configs = std::sync::Arc::new(configs);
                    panel::started(configs.clone());
                    run_observed(&configs, Mode::Monitor, &STOP, |_, _| {}, &panel::activity);
                }
                Err(e) => panel::failed(e),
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
    static SHOWN: AtomicU32 = AtomicU32::new(0);
    unsafe fn icon(hwnd: HWND, op: u32) -> bool {
        let mut d: NOTIFYICONDATAW = zeroed();
        d.cbSize = std::mem::size_of_val(&d) as u32;
        d.hWnd = hwnd;
        d.uID = 1;
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        d.uCallbackMessage = CALLBACK;
        let state = panel::state();
        d.hIcon = LoadImageW(
            GetModuleHandleW(null()),
            state as usize as _,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        ) as _;
        if d.hIcon.is_null() {
            d.hIcon = LoadIconW(null_mut(), IDI_APPLICATION)
        }
        let tip = wide(&format!("SZU Net · {}", state.label()));
        d.szTip[..tip.len()].copy_from_slice(&tip);
        let ok = Shell_NotifyIconW(op, &d) != 0;
        if ok {
            SHOWN.store(state as u32, Ordering::Relaxed);
        }
        ok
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
            2 => panel::open(true),
            3 => {
                STOP.store(true, Ordering::Release);
                SetTimer(h, 2, 200, None);
            }
            4 => {
                if startup(true).is_err() {
                    MessageBoxW(h, w!("无法更新开机自启动设置"), TITLE, MB_ICONERROR);
                } else {
                    panel::sync_startup();
                }
            }
            5 => {
                if panel::close() {
                    DestroyWindow(h);
                }
            }
            _ => {}
        }
    }
    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            CALLBACK => match l as u32 {
                WM_LBUTTONUP => panel::open(false),
                WM_RBUTTONUP => menu(h),
                _ => {}
            },
            STATUS => panel::open(false),
            WM_TIMER if w == 3 => {
                if SHOWN.load(Ordering::Relaxed) != panel::state() as u32 {
                    icon(h, NIM_MODIFY);
                }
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
            WM_CLOSE => {
                if panel::close() {
                    DestroyWindow(h);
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
        assert!(panel::has_config_error());
        unsafe {
            panel::verify_panel();
        }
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
            panel::register(instance);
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
                if panel::navigate(&msg) {
                    continue;
                }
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
