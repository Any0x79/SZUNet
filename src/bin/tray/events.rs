//! OS callbacks only post messages: no I/O, worker joins or UI calls on system threads.
use super::*;
use std::{ffi::c_void, os::windows::ffi::OsStrExt, sync::atomic::AtomicPtr};
use windows_sys::Win32::{
    NetworkManagement::{IpHelper::*, WiFi::*},
    Networking::WinSock::AF_INET,
    Storage::FileSystem::*,
    System::Threading::INFINITE,
};

static WINDOW: AtomicPtr<c_void> = AtomicPtr::new(null_mut());
pub(super) fn post(message: u32) {
    let h = WINDOW.load(Ordering::Acquire);
    if !h.is_null() {
        unsafe {
            PostMessageW(h, message, 0, 0);
        }
    }
}
unsafe extern "system" fn interface(
    _: *const c_void,
    _: *const MIB_IPINTERFACE_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    post(NETWORK);
}
unsafe extern "system" fn address(
    _: *const c_void,
    _: *const MIB_UNICASTIPADDRESS_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    post(NETWORK);
}
unsafe extern "system" fn route(
    _: *const c_void,
    row: *const MIB_IPFORWARD_ROW2,
    _: MIB_NOTIFICATION_TYPE,
) {
    if row.is_null() || (*row).DestinationPrefix.PrefixLength == 0 {
        post(NETWORK);
    }
}
unsafe extern "system" fn wireless(info: *mut L2_NOTIFICATION_DATA, _: *mut c_void) {
    if let Some(n) = info.as_ref() {
        let code = n.NotificationCode as i32;
        if n.NotificationSource == WLAN_NOTIFICATION_SOURCE_ACM
            && (code == wlan_notification_acm_connection_complete
                || code == wlan_notification_acm_disconnected)
        {
            post(NETWORK);
        }
    }
}

pub(super) struct Sources {
    net: [HANDLE; 3],
    wifi: HANDLE,
    dir: HANDLE,
}
impl Sources {
    pub unsafe fn subscribe(h: HWND) -> Self {
        WINDOW.store(h, Ordering::Release);
        let mut s = Self {
            net: [null_mut(); 3],
            wifi: null_mut(),
            dir: INVALID_HANDLE_VALUE,
        };
        // IP Helper also works without WLAN AutoConfig on wired-only machines.
        NotifyIpInterfaceChange(AF_INET, Some(interface), null(), 0, &mut s.net[0]);
        NotifyUnicastIpAddressChange(AF_INET, Some(address), null(), 0, &mut s.net[1]);
        NotifyRouteChange2(AF_INET, Some(route), null(), 0, &mut s.net[2]);
        let mut client = null_mut();
        if WlanOpenHandle(2, null(), &mut 0, &mut client) == 0 {
            if WlanRegisterNotification(
                client,
                WLAN_NOTIFICATION_SOURCE_ACM,
                0,
                Some(wireless),
                null(),
                null(),
                null_mut(),
            ) == 0
            {
                s.wifi = client;
            } else {
                WlanCloseHandle(client, null());
            }
        }
        s.watch(h);
        s
    }

    // Observe the parent so editors which atomically replace the INI work too.
    unsafe fn watch(&mut self, h: HWND) {
        if self.dir != INVALID_HANDLE_VALUE {
            FindCloseChangeNotification(self.dir);
            self.dir = INVALID_HANDLE_VALUE;
        }
        if let Some(parent) = path().parent() {
            let name: Vec<u16> = parent.as_os_str().encode_wide().chain(Some(0)).collect();
            self.dir = FindFirstChangeNotificationW(
                name.as_ptr(),
                0,
                FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_SIZE,
            );
        }
        if self.dir == INVALID_HANDLE_VALUE {
            SetTimer(h, WATCH_RETRY, 15000, None);
        } else {
            KillTimer(h, WATCH_RETRY);
        }
    }

    pub unsafe fn dispatch(&mut self, h: HWND) {
        let mut msg = zeroed();
        loop {
            let count = u32::from(self.dir != INVALID_HANDLE_VALUE);
            let result = MsgWaitForMultipleObjectsEx(
                count,
                &self.dir,
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            );
            if result == WAIT_FAILED {
                if count == 0 {
                    break;
                }
                self.watch(h);
                continue;
            }
            if count == 1 && result == WAIT_OBJECT_0 {
                if FindNextChangeNotification(self.dir) == 0 {
                    self.watch(h);
                }
                if stamp() != WATCH.lock().unwrap().0 {
                    SetTimer(h, CONFIG_SETTLE, 300, None);
                }
            }
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return;
                }
                if msg.hwnd == h && msg.message == WM_TIMER && msg.wParam == WATCH_RETRY {
                    self.watch(h);
                    SetTimer(h, CONFIG_SETTLE, 300, None);
                } else if !panel::navigate(&msg) {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}
impl Drop for Sources {
    fn drop(&mut self) {
        WINDOW.store(null_mut(), Ordering::Release);
        unsafe {
            for handle in self.net {
                if !handle.is_null() {
                    CancelMibChangeNotify2(handle);
                }
            }
            if !self.wifi.is_null() {
                WlanCloseHandle(self.wifi, null());
            }
            if self.dir != INVALID_HANDLE_VALUE {
                FindCloseChangeNotification(self.dir);
            }
        }
    }
}
