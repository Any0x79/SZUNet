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
    mod events;
    mod panel;
    use std::sync::Arc;
    use szu_net::{config, run_signaled, MonitorEvents};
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
    thread_local! {
        static HOST: std::cell::Cell<HWND> = const { std::cell::Cell::new(null_mut()) };
    }
    const RESTART_MONITOR: u32 = WM_APP + 4;
    const NETWORK: u32 = WM_APP + 5;
    const UPDATE: u32 = WM_APP + 6;
    const FINISHED: u32 = WM_APP + 7;
    const NETWORK_SETTLE: usize = 4;
    const CONFIG_SETTLE: usize = 5;
    const WATCH_RETRY: usize = 6;
    const RETRY_DHCP: usize = 7;
    const STATUS: u32 = WM_APP + 3;
    const CLASS: *const u16 = w!("SzuNetTrayWindow");
    const TITLE: *const u16 = w!("SZU Net");
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    static STOP: AtomicBool = AtomicBool::new(false);
    static CREATED: AtomicU32 = AtomicU32::new(0);
    struct Worker {
        events: Arc<MonitorEvents>,
        thread: JoinHandle<()>,
    }
    static WORKER: Mutex<Option<Worker>> = Mutex::new(None);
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
        events::post(UPDATE);
        let events = Arc::new(MonitorEvents::default());
        let signal = events.clone();
        let thread = thread::spawn(move || {
            let result = config::load(path(), None, None);
            // Ignore the password encryption write performed during loading.
            *WATCH.lock().unwrap() = (stamp(), false);
            match result {
                Ok(configs) => {
                    let configs = std::sync::Arc::new(configs);
                    panel::started(configs.clone());
                    events::post(UPDATE);
                    run_signaled(&configs, &signal, &|event| {
                        panel::activity(event);
                        events::post(UPDATE);
                    });
                }
                Err(e) => panel::failed(e),
            }
            events::post(UPDATE);
            events::post(FINISHED);
        });
        *WORKER.lock().unwrap() = Some(Worker { events, thread });
    }
    fn cancel() {
        STOP.store(true, Ordering::Release);
        if let Some(w) = WORKER.lock().unwrap().as_ref() {
            w.events.stop();
        }
    }
    fn restart() {
        cancel();
        if WORKER.lock().unwrap().is_none() {
            launch();
        }
    }
    fn recheck() {
        if let Some(w) = WORKER.lock().unwrap().as_ref() {
            w.events.recheck();
        }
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
    unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            CALLBACK => match l as u32 {
                WM_LBUTTONUP => panel::open(false),
                _ => {}
            },
            STATUS => panel::open(false),
            RESTART_MONITOR => restart(),
            FINISHED => {
                if let Some(worker) = WORKER.lock().unwrap().take() {
                    let _ = worker.thread.join();
                }
                if STOP.load(Ordering::Acquire) {
                    launch();
                }
            }
            UPDATE => {
                if SHOWN.load(Ordering::Relaxed) != panel::state() as u32 && !icon(h, NIM_MODIFY) {
                    SetTimer(h, 1, 2000, None);
                }
                panel::update();
            }
            NETWORK => {
                // Coalesce the address/route/WLAN notifications of one switch.
                KillTimer(h, RETRY_DHCP);
                SetTimer(h, NETWORK_SETTLE, 2000, None);
            }
            WM_POWERBROADCAST => {
                match w as u32 {
                    PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND | PBT_APMRESUMECRITICAL => {
                        KillTimer(h, RETRY_DHCP);
                        SetTimer(h, NETWORK_SETTLE, 2000, None);
                    }
                    PBT_APMSUSPEND => {
                        KillTimer(h, NETWORK_SETTLE);
                        KillTimer(h, RETRY_DHCP);
                    }
                    _ => {}
                }
                return 1;
            }
            WM_TIMER if w == NETWORK_SETTLE => {
                KillTimer(h, w);
                recheck();
                SetTimer(h, RETRY_DHCP, 5000, None);
            }
            WM_TIMER if w == RETRY_DHCP => {
                KillTimer(h, w);
                if panel::state() == szu_net::TrayState::Offline {
                    recheck();
                }
            }
            WM_TIMER if w == CONFIG_SETTLE => {
                KillTimer(h, w);
                if changed() {
                    restart();
                } else if WATCH.lock().unwrap().1 {
                    SetTimer(h, CONFIG_SETTLE, 300, None);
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
                cancel();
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
            HOST.set(h);
            if !icon(h, NIM_ADD) {
                SetTimer(h, 1, 2000, None);
            }
            let mut sources = events::Sources::subscribe(h);
            launch();
            #[cfg(test)]
            assert_ne!(PostMessageW(h, WM_CLOSE, 0, 0), 0);
            sources.dispatch(h);
            drop(sources);
            cancel();
            if let Some(worker) = WORKER.lock().unwrap().take() {
                let _ = worker.thread.join();
            }
            HOST.set(null_mut());
            CloseHandle(mutex);
        }
    }
}
