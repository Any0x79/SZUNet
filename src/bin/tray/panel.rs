//! Modeless Win32 panel. Only the UI thread owns native handles and drafts.
use super::*;
use config::editor::{Document, Fields, IPAD};
use std::{
    cell::{Cell, RefCell},
    sync::{Arc, LazyLock},
};
use szu_net::{
    network::{self, Network},
    Activity,
};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    NetworkManagement::IpHelper::{ConvertInterfaceIndexToLuid, ConvertInterfaceLuidToAlias},
    System::SystemInformation::GetLocalTime,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETMARGINS, ODS_FOCUS,
            ODS_SELECTED,
        },
        HiDpi::*,
        Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled, SetFocus},
    },
};
use zeroize::Zeroizing;

type Profiles = Arc<Vec<config::Config>>;
#[derive(Default)]
struct Snapshot {
    profiles: Option<Profiles>,
    message: String,
    online: bool,
    busy: bool,
    checking: bool,
    adapter: String,
    ip: String,
    time: String,
    error: bool,
}
static SNAP: LazyLock<Mutex<Snapshot>> = LazyLock::new(Default::default);
pub(super) fn reset() {
    *SNAP.lock().unwrap() = Snapshot::default();
}
pub(super) fn started(profiles: Profiles) {
    SNAP.lock().unwrap().profiles = Some(profiles);
}
pub(super) fn failed(e: &str) {
    let mut s = SNAP.lock().unwrap();
    s.message = match e {
        "请填写 username" => "请在设置中填写校园卡账号",
        "profile 无效" => "请选择登录模式",
        "无法读取 UTF-8 config.ini" => "请在设置中填写账号并保存，或检查配置文件编码",
        _ => e,
    }
    .to_owned();
    s.error = true;
}
#[cfg(test)]
pub(super) fn has_config_error() -> bool {
    SNAP.lock().unwrap().error
}
fn alias(n: &Network) -> String {
    unsafe {
        let mut luid = zeroed();
        let mut buf = [0u16; 257];
        if ConvertInterfaceIndexToLuid(n.index, &mut luid) == 0
            && ConvertInterfaceLuidToAlias(&luid, buf.as_mut_ptr(), buf.len()) == 0
        {
            return String::from_utf16_lossy(
                &buf[..buf.iter().position(|&v| v == 0).unwrap_or(buf.len())],
            );
        }
    }
    format!("网卡 {}", n.index)
}
impl Snapshot {
    fn result(&mut self, msg: &str) {
        self.online = szu_net::connected(msg);
        self.message = szu_net::status_zh(msg).trim_end_matches('。').to_owned();
        if szu_net::no_network(msg) {
            self.adapter.clear();
            self.ip.clear();
        }
    }
    fn probe(&mut self, n: &Network, msg: &str) {
        let mut t = unsafe { zeroed() };
        unsafe { GetLocalTime(&mut t) };
        self.time = format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond);
        self.adapter = alias(n);
        self.ip = n.ip.to_string();
        if !self.busy || szu_net::connected(msg) {
            self.result(msg)
        }
        if self.online {
            self.busy = false
        }
    }
}
pub(super) fn activity(event: Activity<'_>) {
    let mut s = SNAP.lock().unwrap();
    match event {
        Activity::Probe(n, msg) => s.probe(n, msg),
        Activity::Authenticating => {
            s.busy = true;
            s.online = false;
        }
        Activity::Finished(msg) => {
            s.busy = false;
            s.result(msg);
        }
    }
}
fn manual() {
    let mut s = SNAP.lock().unwrap();
    if s.checking || s.busy {
        return;
    }
    let Some(profiles) = s.profiles.clone() else {
        return;
    };
    s.checking = true;
    drop(s);
    thread::spawn(move || {
        let result = szu_net::check_access(&profiles);
        let mut s = SNAP.lock().unwrap();
        if !s
            .profiles
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &profiles))
        {
            return;
        }
        s.checking = false;
        match result {
            Ok((n, msg)) => s.probe(&n, msg),
            Err(e) => s.result(e),
        }
    });
}

const PANEL: *const u16 = w!("SzuNetPanel");
const W: i32 = 388;
const H: i32 = 424;
const WHITE: u32 = 0xffffff;
const INK: u32 = 0x342820;
const SUB: u32 = 0x786859;
const BLUE: u32 = 0xb55f00;
const SOFT: u32 = 0xfbf8f6;
const STATUS_TAB: i32 = 10;
const SETTINGS: i32 = 11;
const CHECK: i32 = 120;
const USER: i32 = 201;
const PASS: i32 = 202;
const MODE: i32 = 203;
const DEVICE: i32 = 204;
const INTERVAL: i32 = 205;
const STARTUP: i32 = 206;
const ADVANCED: i32 = 207;
const SPLIT: i32 = 301;
const TUSER: i32 = 302;
const TPASS: i32 = 303;
const NET: i32 = 304;
const TNET: i32 = 305;
const UA: i32 = 306;
const BACK: i32 = 307;
const CANCEL: i32 = 401;
const SAVE: i32 = 402;
const ERROR: i32 = 403;
const BASE: usize = 0;
const FORM: usize = 1;
const EXTRA: usize = 2;

struct Draft {
    doc: Document,
    adapters: Vec<String>,
    start: Option<bool>,
    source: usize,
}
thread_local! {
    static WINDOW:Cell<HWND>=const{Cell::new(null_mut())};
    static PAGE:Cell<usize>=const{Cell::new(BASE)};
    static DIRTY:Cell<bool>=const{Cell::new(false)};
    static LOADING:Cell<bool>=const{Cell::new(false)};
    static DRAFT:RefCell<Option<Draft>>=const{RefCell::new(None)};
    static FONTS:Cell<[HFONT;3]>=const{Cell::new([null_mut();3])};
    static COLOR:Cell<u32>=const{Cell::new(INK)};
}
unsafe fn item(id: i32) -> HWND {
    GetDlgItem(WINDOW.get(), id)
}
unsafe fn send(id: i32, msg: u32, w: usize, l: isize) -> isize {
    SendMessageW(item(id), msg, w, l)
}
unsafe fn set(id: i32, s: &str) {
    if value(id) != s {
        SetWindowTextW(item(id), wide(s).as_ptr());
    }
}
unsafe fn read(id: i32) -> Zeroizing<String> {
    let h = item(id);
    let mut buf = Zeroizing::new(vec![0u16; GetWindowTextLengthW(h) as usize + 1]);
    let n = GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32);
    Zeroizing::new(String::from_utf16_lossy(&buf[..n as usize]))
}
unsafe fn value(id: i32) -> String {
    read(id).to_string()
}
unsafe fn enable(id: i32, on: bool) {
    EnableWindow(item(id), i32::from(on));
}
unsafe fn checked(id: i32) -> bool {
    send(id, BM_GETCHECK, 0, 0) == 1
}
unsafe fn tick(id: i32, on: bool) {
    send(id, BM_SETCHECK, on as usize, 0);
}
unsafe fn choice(id: i32) -> usize {
    send(id, CB_GETCURSEL, 0, 0) as usize
}
unsafe fn choose(id: i32, index: usize) {
    send(id, CB_SETCURSEL, index, 0);
}
unsafe fn add(id: i32, s: &str) {
    send(id, CB_ADDSTRING, 0, wide(s).as_ptr() as _);
}
unsafe fn cue(id: i32, text: &str) {
    send(id, EM_SETCUEBANNER, 1, wide(text).as_ptr() as _);
}
fn px(n: i32, dpi: u32) -> i32 {
    (n * dpi as i32 + 48) / 96
}
unsafe fn resize(h: HWND, dpi: u32, pos: Option<RECT>) {
    let mut r = RECT {
        left: 0,
        top: 0,
        right: px(W, dpi),
        bottom: px(H, dpi),
    };
    AdjustWindowRectExForDpi(&mut r, GetWindowLongW(h, GWL_STYLE) as u32, 0, 0, dpi);
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = match pos {
        Some(v) => (v.left, v.top),
        None => {
            let mut a: RECT = zeroed();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut a as *mut RECT).cast(), 0);
            (
                a.left + (a.right - a.left - w).max(0) / 2,
                a.top + (a.bottom - a.top - ht).max(0) / 2,
            )
        }
    };
    SetWindowPos(h, null_mut(), x, y, w, ht, SWP_NOZORDER | SWP_NOACTIVATE);
    let fonts = [(14, 400), (15, 600), (20, 600)].map(|(size, weight)| {
        CreateFontW(
            -px(size, dpi),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            CLEARTYPE_QUALITY as _,
            0,
            w!("Microsoft YaHei UI"),
        )
    });
    let old = FONTS.replace(fonts);
    layout(h, dpi);
    for f in old {
        if !f.is_null() {
            DeleteObject(f);
        }
    }
}
unsafe fn layout(h: HWND, dpi: u32) {
    let p = |v| px(v, dpi);
    let fonts = FONTS.get();
    let control = |id: i32,
                   class: *const u16,
                   text: &str,
                   style: u32,
                   x: i32,
                   y: i32,
                   width: i32,
                   height: i32,
                   font: usize| {
        let mut child = item(id);
        if child.is_null() {
            let ex = if matches!(id, USER | PASS | INTERVAL | TUSER | TPASS | UA) {
                WS_EX_CLIENTEDGE
            } else {
                0
            };
            child = CreateWindowExW(
                ex,
                class,
                wide(text).as_ptr(),
                WS_CHILD | style,
                p(x),
                p(y),
                p(width),
                p(height),
                h,
                id as usize as _,
                GetModuleHandleW(null()),
                null(),
            );
        } else {
            MoveWindow(child, p(x), p(y), p(width), p(height), 1);
        }
        SendMessageW(child, WM_SETFONT, fonts[font] as _, 1);
    };
    let button = |id, s, x, y, w, ht| {
        control(
            id,
            w!("BUTTON"),
            s,
            WS_TABSTOP | BS_OWNERDRAW as u32,
            x,
            y,
            w,
            ht,
            1,
        )
    };
    let label = |id, s, x, y, w, ht, style, font| {
        control(id, w!("STATIC"), s, 0x80 | style as u32, x, y, w, ht, font)
    };
    let edit = |id, y, style: i32, max| {
        control(
            id,
            w!("EDIT"),
            "",
            WS_TABSTOP | (ES_AUTOHSCROLL | style) as u32,
            133,
            y,
            230,
            28,
            0,
        );
        send(id, EM_SETLIMITTEXT, max, 0);
        send(id, EM_SETMARGINS, 3, (p(6) | p(5) << 16) as _);
    };
    let combo = |id, y| {
        control(
            id,
            w!("COMBOBOX"),
            "",
            WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
            133,
            y,
            230,
            200,
            0,
        )
    };
    let checkbox = |id, s, y| {
        control(
            id,
            w!("BUTTON"),
            s,
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            25,
            y,
            335,
            25,
            0,
        )
    };
    button(STATUS_TAB, "运行状态", 18, 5, 96, 42);
    button(SETTINGS, "设置", 121, 5, 68, 42);
    label(110, "", 15, 69, 358, 32, 1, 2);
    label(116, "", 15, 106, 358, 41, 1, 0);
    for (i, text) in ["登录模式", "网络接口", "IPv4 地址", "检测间隔", "上次检测"]
        .iter()
        .enumerate()
    {
        let y = 163 + 36 * i as i32;
        label(101 + i as i32, text, 35, y, 90, 23, 0, 0);
        label(111 + i as i32, "—", 130, y, 222, 23, 2 | 0x4000, 0);
    }
    button(CHECK, "立即检测", 123, 365, 142, 36);
    for (i, text) in [
        "校园卡账号",
        "密码",
        "登录模式",
        "设备类型",
        "检测间隔（秒）",
    ]
    .iter()
    .enumerate()
    {
        label(211 + i as i32, text, 25, 73 + 43 * i as i32, 107, 23, 0, 0);
    }
    edit(USER, 69, 0, 253);
    edit(PASS, 112, ES_PASSWORD, 1024);
    combo(MODE, 155);
    combo(DEVICE, 198);
    edit(INTERVAL, 241, ES_NUMBER, 5);
    checkbox(STARTUP, "开机自启动", 280);
    button(ADVANCED, "高级设置  ›", 18, 308, 110, 30);
    button(BACK, "‹  返回设置", 18, 55, 110, 30);
    checkbox(SPLIT, "教学区使用独立账号", 93);
    for (i, text) in [
        "教学区账号",
        "教学区密码",
        "宿舍区网卡",
        "教学区网卡",
        "自定义 UA",
    ]
    .iter()
    .enumerate()
    {
        label(311 + i as i32, text, 25, 133 + 42 * i as i32, 107, 23, 0, 0);
    }
    edit(TUSER, 129, 0, 253);
    edit(TPASS, 171, ES_PASSWORD, 1024);
    combo(NET, 213);
    combo(TNET, 255);
    edit(UA, 297, 0, 512);
    label(ERROR, "", 24, 340, 343, 35, 0, 0);
    button(CANCEL, "取消", 136, 377, 94, 34);
    button(SAVE, "保存并应用", 240, 377, 123, 34);
}
unsafe fn paint_button(d: &DRAWITEMSTRUCT) {
    let id = d.CtlID as i32;
    let h = d.hwndItem;
    let dc = d.hDC;
    let mut r = d.rcItem;
    let p = |n| px(n, GetDpiForWindow(h));
    let pressed = d.itemState & ODS_SELECTED != 0;
    let active = if PAGE.get() == BASE {
        STATUS_TAB
    } else {
        SETTINGS
    };
    let main = matches!(id, CHECK | SAVE);
    let bg = GetStockObject(DC_BRUSH);
    let previous = SelectObject(dc, bg);
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    SetDCBrushColor(dc, WHITE);
    FillRect(dc, &r, bg);
    let enabled = IsWindowEnabled(h) != 0;
    if main || id == CANCEL || pressed {
        let color = if !enabled {
            0xe9e5e1
        } else if pressed {
            0x924700
        } else if main {
            BLUE
        } else {
            0xf3efeb
        };
        SetDCBrushColor(dc, color);
        RoundRect(dc, 0, 0, r.right + 1, r.bottom + 1, p(12), p(12));
    }
    if id == active {
        SetDCBrushColor(dc, BLUE);
        let mid = r.right / 2;
        RoundRect(
            dc,
            mid - p(16),
            r.bottom - p(4),
            mid + p(16),
            r.bottom,
            p(3),
            p(3),
        );
    }
    let font = SelectObject(dc, FONTS.get()[usize::from(id == active || main)]);
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(
        dc,
        if !enabled {
            SUB
        } else if main || pressed {
            WHITE
        } else if matches!(id, BACK | ADVANCED) || id == active {
            BLUE
        } else {
            INK
        },
    );
    let text = wide(&value(id));
    DrawTextW(
        dc,
        text.as_ptr(),
        -1,
        &mut r,
        DT_SINGLELINE | DT_CENTER | DT_VCENTER | DT_NOPREFIX,
    );
    if d.itemState & ODS_FOCUS != 0
        && SendMessageW(WINDOW.get(), WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
    {
        InflateRect(&mut r, -p(3), -p(3));
        DrawFocusRect(dc, &r);
    }
    SelectObject(dc, font);
    SelectObject(dc, pen);
    SelectObject(dc, previous);
}
unsafe fn paint(h: HWND) {
    let mut ps = zeroed();
    let dc = BeginPaint(h, &mut ps);
    let p = |n| px(n, GetDpiForWindow(h));
    let bg = GetStockObject(DC_BRUSH);
    let old = SelectObject(dc, bg);
    let pen = SelectObject(dc, GetStockObject(NULL_PEN));
    SetDCBrushColor(dc, WHITE);
    FillRect(dc, &ps.rcPaint, bg);
    SetDCBrushColor(dc, 0xeeeae6);
    Rectangle(dc, 0, p(47), p(W), p(47) + 2);
    if PAGE.get() == BASE {
        SetDCBrushColor(dc, SOFT);
        RoundRect(dc, p(18), p(146), p(W - 18), p(342), p(18), p(18));
    }
    SelectObject(dc, old);
    SelectObject(dc, pen);
    EndPaint(h, &ps);
}

unsafe fn refresh() {
    if PAGE.get() != BASE {
        return;
    }
    let s = SNAP.lock().unwrap();
    let (title, desc, color) = if s.error {
        ("配置需要修改", s.message.as_str(), 0x2828b8)
    } else if s.busy {
        ("正在认证", "等待认证结果并验证外网连接", BLUE)
    } else if s.checking || s.message.is_empty() {
        ("正在检测校园网", "正在检查外网连接", BLUE)
    } else if s.online {
        ("校园网已连接", "网络正常，正在后台监控", 0x467c0b)
    } else {
        ("尚未连接", s.message.as_str(), 0x235aa4)
    };
    COLOR.set(color);
    set(110, title);
    set(116, desc);
    let show = |id, s: &str| set(id, if s.is_empty() { "—" } else { s });
    if let Some(list) = s.profiles.as_ref() {
        let mode = if list.len() == 2 {
            "自动模式"
        } else if list[0].kind == "dorm" {
            "宿舍区"
        } else {
            "教学区"
        };
        set(111, mode);
        set(114, &format!("{} 秒", list[0].interval));
    } else {
        set(111, "—");
        set(114, "—");
    }
    show(112, &s.adapter);
    show(113, &s.ip);
    show(115, &s.time);
    enable(CHECK, s.profiles.is_some() && !s.busy && !s.checking);
}
unsafe fn split_controls() {
    let split = checked(SPLIT);
    enable(TUSER, split);
    enable(TPASS, split);
    set(
        211,
        if split {
            "宿舍区账号"
        } else {
            "校园卡账号"
        },
    );
    set(212, if split { "宿舍区密码" } else { "密码" });
}
unsafe fn load_form() -> Result<(), &'static str> {
    let doc = Document::open(path())?;
    let f = &doc.fields;
    for id in [MODE, DEVICE, NET, TNET] {
        send(id, CB_RESETCONTENT, 0, 0);
    }
    for v in ["自动模式", "宿舍区", "教学区"] {
        add(MODE, v)
    }
    for v in ["iPad", "程序默认", "自定义 UA"] {
        add(DEVICE, v)
    }
    choose(MODE, f.mode);
    let dev = match f.ua.as_str() {
        IPAD => 0,
        "" => 1,
        _ => 2,
    };
    choose(DEVICE, dev);
    set(UA, if dev == 2 { &f.ua } else { "" });
    enable(UA, dev == 2);
    cue(UA, "设备类型选择「自定义 UA」后填写");
    set(INTERVAL, &f.interval);
    tick(SPLIT, f.split);
    let mut adapters = vec![String::from("auto")];
    let mut labels = vec![String::from("自动选择（DHCP）")];
    for n in network::list() {
        if !adapters.contains(&n.id) {
            labels.push(format!("{} · {}", alias(&n), n.ip));
            adapters.push(n.id);
        }
    }
    for a in &f.adapters {
        if !adapters.contains(a) {
            labels.push(format!("未连接 · {a}"));
            adapters.push(a.clone());
        }
    }
    for (i, (user, pass, net)) in [(USER, PASS, NET), (TUSER, TPASS, TNET)]
        .into_iter()
        .enumerate()
    {
        set(user, &f.names[i]);
        SetWindowTextW(item(pass), w!(""));
        cue(
            pass,
            if doc.saved[i] {
                "已保存，留空不修改"
            } else {
                "请输入密码"
            },
        );
        for s in &labels {
            add(net, s)
        }
        choose(
            net,
            adapters
                .iter()
                .position(|id| id == &f.adapters[i])
                .unwrap_or(0),
        );
    }
    let start = startup(false).ok();
    tick(STARTUP, start.unwrap_or(false));
    enable(STARTUP, start.is_some());
    split_controls();
    DRAFT.replace(Some(Draft {
        doc,
        adapters,
        start,
        source: 0,
    }));
    Ok(())
}
unsafe fn reload_form() {
    LOADING.set(true);
    DRAFT.replace(None);
    let result = load_form();
    for id in [SAVE, USER, PASS, MODE, DEVICE, INTERVAL, ADVANCED] {
        enable(id, result.is_ok())
    }
    if result.is_err() {
        for id in [USER, PASS, TUSER, TPASS] {
            SetWindowTextW(item(id), w!(""));
        }
        enable(STARTUP, false);
    }
    set(ERROR, result.err().unwrap_or(""));
    DIRTY.set(false);
    LOADING.set(false);
}
pub(super) unsafe fn sync_startup() {
    if WINDOW.get().is_null() {
        return;
    }
    if let Ok(v) = startup(false) {
        tick(STARTUP, v);
        DRAFT.with_borrow_mut(|d| {
            if let Some(d) = d {
                d.start = Some(v)
            }
        });
    }
}
unsafe fn form_save() -> Result<bool, &'static str> {
    let ua = match choice(DEVICE) {
        0 => IPAD.to_owned(),
        1 => String::new(),
        _ => {
            let v = value(UA).trim().to_owned();
            if v.is_empty() {
                switch(EXTRA);
                SetFocus(item(UA));
                return Err("请填写自定义 UA");
            }
            v
        }
    };
    let autostart = checked(STARTUP);
    let (changed, toggle) = DRAFT.with_borrow(|state| -> Result<_, &'static str> {
        let d = state.as_ref().ok_or("无法读取配置")?;
        let mut f = Fields {
            mode: choice(MODE),
            interval: value(INTERVAL),
            ua,
            split: checked(SPLIT),
            names: [value(USER), value(TUSER)],
            adapters: [NET, TNET].map(|id| d.adapters.get(choice(id)).cloned().unwrap_or_default()),
            passwords: [read(PASS), read(TPASS)],
        };
        if f.adapters.iter().any(String::is_empty) {
            return Err("请选择网络接口");
        }
        if !f.split && d.source == 1 {
            // The shared row shows the selected teaching account after a merge.
            f.names.swap(0, 1);
            f.passwords.swap(0, 1);
        }
        let changed = d.doc.save(path(), &f, d.source)?;
        Ok((changed, d.start.is_some_and(|v| v != autostart)))
    })?;
    if toggle && startup(false).map_err(|_| "无法读取开机自启动设置")? != autostart {
        if startup(true).is_err() {
            if changed {
                reload_form();
            }
            return Err("无法修改开机自启动，请检查系统权限");
        }
    }
    DIRTY.set(false);
    Ok(changed)
}
unsafe fn save() -> bool {
    match form_save() {
        Err(e) => {
            if e.contains("教学区") && checked(SPLIT) {
                switch(EXTRA);
            } else if e.contains("密码") || e.contains("账号") || e.contains("间隔") {
                switch(FORM);
            }
            set(ERROR, e);
            false
        }
        Ok(changed) => {
            if changed {
                // One request via the file watcher. Do not also launch a worker here.
                *WATCH.lock().unwrap() = (stamp(), true);
            }
            reload_form();
            switch(BASE);
            true
        }
    }
}
unsafe fn swap_account() {
    let a = value(USER);
    let b = value(TUSER);
    set(USER, &b);
    set(TUSER, &a);
    let a = read(PASS);
    let b = read(TPASS);
    for (id, v) in [(PASS, b), (TPASS, a)] {
        let wide = Zeroizing::new(wide(&v));
        SetWindowTextW(item(id), wide.as_ptr());
    }
}
unsafe fn split_click() {
    let separate = checked(SPLIT);
    let (was_split, source, saved) = DRAFT.with_borrow(|state| {
        state
            .as_ref()
            .map(|d| (d.doc.fields.split, d.source, d.doc.saved))
            .unwrap_or_default()
    });
    let mut next = 0;
    if !separate && (was_split || value(USER) != value(TUSER) || *read(PASS) != *read(TPASS)) {
        let answer=MessageBoxW(WINDOW.get(),w!("保存后将用同一套账号和密码覆盖两区设置。\n\n是：使用宿舍区账号\n否：使用教学区账号\n取消：保留分区设置"),w!("选择共用账号"),MB_YESNOCANCEL|MB_DEFBUTTON3|MB_ICONQUESTION);
        if answer != IDYES && answer != IDNO {
            tick(SPLIT, true);
            return;
        }
        next = usize::from(answer == IDNO);
    } else if !was_split && value(TUSER).is_empty() {
        set(TUSER, &value(USER));
    }
    if source != next {
        swap_account()
    }
    DRAFT.with_borrow_mut(|state| {
        if let Some(d) = state {
            d.source = next
        }
    });
    cue(
        PASS,
        if saved[next] {
            "已保存，留空不修改"
        } else {
            "请输入密码"
        },
    );
    split_controls();
}
unsafe fn switch(page: usize) {
    let h = WINDOW.get();
    if page != BASE && PAGE.get() == BASE && !DIRTY.get() {
        reload_form();
    }
    PAGE.set(page);
    let mut child = GetWindow(h, GW_CHILD);
    while !child.is_null() {
        let id = GetDlgCtrlID(child);
        let show = match id {
            STATUS_TAB | SETTINGS => true,
            100..=199 => page == BASE,
            200..=299 => page == FORM,
            300..=399 => page == EXTRA,
            400..=499 => page != BASE,
            _ => false,
        };
        ShowWindow(child, if show { SW_SHOWNA } else { SW_HIDE });
        child = GetWindow(child, GW_HWNDNEXT);
    }
    refresh();
    for id in [STATUS_TAB, SETTINGS] {
        InvalidateRect(item(id), null(), 1);
    }
    InvalidateRect(h, null(), 1);
    SetFocus(item(match page {
        BASE => STATUS_TAB,
        FORM => SETTINGS,
        _ => BACK,
    }));
}
unsafe fn command(id: i32, code: u32) {
    if LOADING.get() {
        return;
    }
    if matches!(id, USER | PASS | TUSER | TPASS | INTERVAL | UA) && code == EN_CHANGE
        || matches!(id, NET | TNET | MODE | DEVICE) && code == CBN_SELCHANGE
        || matches!(id, SPLIT | STARTUP) && code == BN_CLICKED
    {
        DIRTY.set(true);
        set(ERROR, "");
        if id == SPLIT {
            split_click();
        }
        if id == DEVICE {
            let custom = choice(DEVICE) == 2;
            enable(UA, custom);
            if custom {
                switch(EXTRA);
                SetFocus(item(UA));
            }
        }
        return;
    }
    if code != BN_CLICKED {
        return;
    }
    match id {
        STATUS_TAB => switch(BASE),
        SETTINGS | BACK => switch(FORM),
        ADVANCED => switch(EXTRA),
        CHECK => {
            manual();
            refresh();
        }
        SAVE => {
            save();
        }
        CANCEL => {
            reload_form();
            switch(BASE);
        }
        2 => {
            close();
        }
        _ => {}
    }
}
pub(super) unsafe fn close() -> bool {
    let h = WINDOW.get();
    if h.is_null() {
        return true;
    }
    if IsWindowEnabled(h) == 0 {
        return false;
    }
    if DIRTY.get() {
        match MessageBoxW(
            h,
            w!("要保存设置更改吗？\n选择“否”将放弃本次编辑。"),
            TITLE,
            MB_YESNOCANCEL | MB_ICONQUESTION,
        ) {
            IDYES => {
                if PAGE.get() == BASE {
                    switch(FORM);
                }
                if !save() {
                    return false;
                }
            }
            IDNO => {}
            _ => return false,
        }
    }
    DestroyWindow(h) != 0
}
pub(super) unsafe fn register(instance: HINSTANCE) {
    let mut wc: WNDCLASSW = zeroed();
    wc.lpfnWndProc = Some(window_proc);
    wc.hInstance = instance;
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.hIcon = LoadIconW(instance, 101usize as _);
    wc.lpszClassName = PANEL;
    RegisterClassW(&wc);
}
pub(super) unsafe fn open(settings: bool) {
    let mut h = WINDOW.get();
    if h.is_null() {
        h = CreateWindowExW(
            0,
            PANEL,
            TITLE,
            WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            W,
            H,
            null_mut(),
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if h.is_null() {
            return;
        }
        WINDOW.set(h);
        SendMessageW(
            h,
            WM_CHANGEUISTATE,
            (UIS_SET | UISF_HIDEFOCUS << 16) as _,
            0,
        );
        LOADING.set(true);
        resize(h, GetDpiForWindow(h), None);
        LOADING.set(false);
        SetTimer(h, 1, 400, None);
    }
    if IsWindowEnabled(h) == 0 {
        return;
    }
    if IsIconic(h) != 0 {
        ShowWindow(h, SW_RESTORE);
    }
    switch(if settings { FORM } else { BASE });
    #[cfg(not(test))]
    {
        ShowWindow(h, SW_SHOW);
        SetForegroundWindow(h);
    }
}
pub(super) unsafe fn navigate(msg: &MSG) -> bool {
    let h = WINDOW.get();
    if h.is_null() || (msg.hwnd != h && IsChild(h, msg.hwnd) == 0) {
        return false;
    }
    if msg.message == WM_KEYDOWN && msg.wParam == 9 {
        SendMessageW(
            h,
            WM_CHANGEUISTATE,
            (UIS_CLEAR | UISF_HIDEFOCUS << 16) as _,
            0,
        );
    }
    IsDialogMessageW(h, msg) != 0
}
unsafe extern "system" fn window_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => command((w & 65535) as i32, (w >> 16) as u32),
        WM_TIMER => refresh(),
        WM_CLOSE => {
            close();
        }
        WM_PAINT => paint(h),
        WM_ERASEBKGND => return 1,
        WM_DRAWITEM => {
            if l != 0 {
                paint_button(&*(l as *const DRAWITEMSTRUCT));
            }
            return 1;
        }
        WM_CTLCOLORSTATIC => {
            let dc = w as HDC;
            let id = GetDlgCtrlID(l as HWND);
            let bg = if matches!(id,101..=105|111..=115) {
                SOFT
            } else {
                WHITE
            };
            let fg = match id {
                110 => COLOR.get(),
                ERROR => 0x2828b8,
                101..=105 | 116 => SUB,
                _ => INK,
            };
            SetTextColor(dc, fg);
            SetBkColor(dc, bg);
            SetDCBrushColor(dc, bg);
            return GetStockObject(DC_BRUSH) as _;
        }
        WM_DPICHANGED => {
            if WINDOW.get() == h && l != 0 {
                resize(h, (w & 65535) as u32, Some(*(l as *const RECT)));
            }
        }
        WM_NCDESTROY => {
            WINDOW.set(null_mut());
            PAGE.set(BASE);
            DIRTY.set(false);
            DRAFT.replace(None);
            for f in FONTS.replace([null_mut(); 3]) {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
            return DefWindowProcW(h, msg, w, l);
        }
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

#[cfg(test)]
pub(super) unsafe fn verify_panel() {
    // The lifecycle test owns an isolated tray and a missing temporary INI.
    open(false);
    let h = WINDOW.get();
    assert!(!h.is_null());
    open(true);
    assert_eq!(WINDOW.get(), h);
    assert_eq!(PAGE.get(), FORM);
    assert_eq!(choice(MODE), 0);
    set(USER, "test-draft");
    switch(BASE);
    switch(FORM);
    assert_eq!(value(USER), "test-draft");
    for dpi in [96, 120, 144] {
        resize(h, dpi, None);
        let mut origin: POINT = zeroed();
        ClientToScreen(h, &mut origin);
        for page in [BASE, FORM, EXTRA] {
            switch(page);
            let mut child = GetWindow(h, GW_CHILD);
            let mut bounds: Vec<RECT> = Vec::new();
            while !child.is_null() {
                let id = GetDlgCtrlID(child);
                if GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0 {
                    let mut r: RECT = zeroed();
                    assert_ne!(GetWindowRect(child, &mut r), 0);
                    OffsetRect(&mut r, -origin.x, -origin.y);
                    assert!(
                        r.left >= 0
                            && r.right <= px(W, dpi) + 1
                            && r.top >= 0
                            && r.bottom <= px(H, dpi) + 1,
                        "control {id} at {dpi}"
                    );
                    for previous in &bounds {
                        let mut intersection: RECT = zeroed();
                        assert_eq!(
                            IntersectRect(&mut intersection, previous, &r),
                            0,
                            "overlap at control {id} ({dpi})"
                        );
                    }
                    bounds.push(r);
                }
                child = GetWindow(child, GW_HWNDNEXT);
            }
            assert!(bounds.len() >= 10);
        }
    }
    command(CANCEL, BN_CLICKED);
    assert!(close());
    assert!(WINDOW.get().is_null());
    assert!(!path().exists());
}
