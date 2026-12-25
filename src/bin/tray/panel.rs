//! Modeless Win32 panel. Only the UI thread owns native handles and drafts.
mod ink;
mod motion;
mod theme;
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
use theme::colors;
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
    state: szu_net::TrayState,
    online: bool,
    busy: bool,
    checking: bool,
    adapter: String,
    ip: String,
    time: String,
    error: bool,
}
static SNAP: LazyLock<Mutex<Snapshot>> = LazyLock::new(Default::default);
pub(super) fn state() -> szu_net::TrayState {
    SNAP.lock().unwrap().state
}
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
        self.state = szu_net::TrayState::from_result(msg);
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
            s.state = szu_net::TrayState::Retry;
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
        drop(s);
        events::post(UPDATE);
    });
}

const PANEL: *const u16 = w!("SzuNetPanel");
const W: i32 = 388;
const H: i32 = 436;
const THEME_REFRESH: u32 = WM_APP + 8;
const DEVICES:[(&str,&str);4]=[
    ("iPad",IPAD),
    ("电脑","Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"),
    ("安卓","Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"),
    ("系统默认",""),
];
const CUSTOM: usize = DEVICES.len();
fn device_index(ua: &str) -> usize {
    DEVICES
        .iter()
        .position(|&(_, value)| value == ua)
        .unwrap_or(CUSTOM)
}

const STATUS_TAB: i32 = 10;
const SETTINGS: i32 = 11;
const CHECK: i32 = 120;
const RESTART: i32 = 121;
const EXIT_APP: i32 = 122;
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
    static FONTS:Cell<[HFONT;4]>=const{Cell::new([null_mut();4])};
    static COLOR:Cell<u32>=const{Cell::new(0)};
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
    send(id, EM_SETCUEBANNER, 0, wide(text).as_ptr() as _);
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
    // Native edits, drop-down lists and the emergency GDI fallback.
    let face = w!("Microsoft YaHei UI");
    let fonts = [(14, 400), (15, 400), (20, 600), (14, 600)].map(|(size, weight)| {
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
            face,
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
            child = CreateWindowExW(
                0,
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
            if matches!(id, MODE | DEVICE | NET | TNET | STARTUP | SPLIT) {
                SetWindowSubclass(child, Some(theme::face), 1, 0);
            } else if matches!(id, PASS | TPASS | UA) {
                SetWindowSubclass(child, Some(theme::hint), 2, 0);
            }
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
        );
        SetWindowSubclass(item(id), Some(motion::button), 4, 0);
    };
    let label = |id, s, x, y, w, ht, style, font| {
        control(id, w!("STATIC"), s, 0x80 | style as u32, x, y, w, ht, font);
        SetWindowSubclass(item(id), Some(theme::label), 3, 0);
    };
    let edit = |id, y, style: i32, max| {
        control(
            id,
            w!("EDIT"),
            "",
            WS_TABSTOP | (ES_AUTOHSCROLL | style) as u32,
            137,
            y + 4,
            222,
            20,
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
    button(STATUS_TAB, "运行状态", 10, 4, 86, 42);
    button(SETTINGS, "设置", 99, 4, 56, 42);
    label(110, "", 52, 74, 311, 29, 0, 2);
    label(116, "", 30, 104, 332, 36, 0, 0);
    for (i, name) in ["网络接口", "IPv4 地址"].iter().enumerate() {
        let x = i as i32 * 186;
        label(102 + i as i32, name, x + 40, 161, 138, 22, 0, 0);
        label(112 + i as i32, "—", x + 25, 189, 155, 28, 0x4000, 1);
    }
    for (i, (id, name)) in [(101, "登录模式"), (104, "检测间隔"), (105, "上次检测")]
        .into_iter()
        .enumerate()
    {
        let y = 246 + i as i32 * 37;
        label(id, name, 28, y, 93, 22, 0, 0);
        label(id + 10, "—", 129, y, 230, 22, 2, 0);
    }
    label(117, "", 163, 14, 209, 24, 2, 0);
    button(EXIT_APP, "退出程序", 12, 379, 116, 36);
    button(RESTART, "重新运行", 136, 379, 116, 36);
    button(CHECK, "立即检测", 260, 379, 116, 36);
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
        label(
            211 + i as i32,
            text,
            25,
            if i < 2 {
                71 + 43 * i as i32
            } else {
                171 + 39 * (i as i32 - 2)
            },
            107,
            23,
            0,
            0,
        );
    }
    edit(USER, 69, 0, 253);
    edit(PASS, 112, ES_PASSWORD, 1024);
    combo(MODE, 169);
    combo(DEVICE, 208);
    edit(INTERVAL, 247, ES_NUMBER, 5);
    checkbox(STARTUP, "开机自启动", 281);
    button(ADVANCED, "高级设置", 12, 317, 364, 42);
    button(BACK, "‹  返回设置", 17, 55, 110, 30);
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
        label(
            311 + i as i32,
            text,
            25,
            if i < 2 {
                128 + 40 * i as i32
            } else {
                220 + 39 * (i as i32 - 2)
            },
            107,
            23,
            0,
            0,
        );
    }
    edit(TUSER, 126, 0, 253);
    edit(TPASS, 166, ES_PASSWORD, 1024);
    combo(NET, 218);
    combo(TNET, 257);
    edit(UA, 296, 0, 512);
    label(ERROR, "", 160, 2, 216, 44, 0, 0);
    button(CANCEL, "取消", 138, 385, 96, 36);
    button(SAVE, "保存并应用", 244, 385, 124, 36);
}
unsafe fn paint_button(d: &DRAWITEMSTRUCT) {
    let id = d.CtlID as i32;
    let h = d.hwndItem;
    let dc = d.hDC;
    let mut r = d.rcItem;
    let p = |n| px(n, GetDpiForWindow(h));
    let c = colors();
    let pressed = d.itemState & ODS_SELECTED != 0;
    let active = if PAGE.get() == BASE {
        STATUS_TAB
    } else {
        SETTINGS
    };
    let main = matches!(id, CHECK | SAVE);
    let link = matches!(id, BACK | ADVANCED);
    let enabled = IsWindowEnabled(h) != 0;
    let card = id == ADVANCED;
    let done = id == SAVE && motion::saved();
    let (hot, depth) = motion::state(id);
    let filled = main || card || matches!(id, CANCEL | RESTART | EXIT_APP) || pressed;
    let fill = if !enabled {
        c.card
    } else if done {
        c.ok
    } else if pressed && !card {
        c.pressed
    } else if main {
        motion::blend(c.accent, c.pressed, 0.45 * hot)
    } else if card {
        motion::blend(c.card, c.field, if pressed { 1. } else { hot })
    } else {
        motion::blend(c.field, c.text, 0.08 * hot)
    };
    let fg = if !enabled {
        c.dim
    } else if main || (pressed && !card) {
        c.on_accent
    } else if id == BACK {
        c.accent
    } else if matches!(id, STATUS_TAB | SETTINGS) && id != active {
        motion::blend(c.dim, c.text, hot)
    } else {
        c.text
    };
    let text = value(id);
    let strong = main || id == BACK || id == active;
    let style = ink::Style {
        size: 14.0 * GetDpiForWindow(h) as f32 / 96. * (1. - 0.025 * depth),
        strong,
        align: if link { DT_LEFT } else { DT_CENTER },
        left: if card {
            p(39) as f32
        } else if link {
            p(8) as f32
        } else {
            0.
        },
        ..Default::default()
    };
    if !ink::paint(dc, r, c.base, |canvas| {
        if filled {
            let inset = depth * p(1) as f32;
            canvas.rounded(
                [inset * 2., inset, canvas.w - inset * 2., canvas.h - inset],
                p(if card { 8 } else { 6 }) as f32,
                fill,
                if card { c.stroke } else { fill },
            );
        }
        if card {
            let unit = GetDpiForWindow(h) as f32 / 96.;
            let mid = canvas.h / 2.;
            let tone = motion::blend(c.dim, c.accent, hot);
            for (dy, knob) in [(-4., 18.), (4., 24.)] {
                let y = mid + dy * unit;
                let x = knob * unit;
                canvas.line((13. * unit, y), (29. * unit, y), 1.4 * unit, tone);
                let k = 2.6 * unit;
                canvas.rounded([x - k, y - k, x + k, y + k], k, fill, tone);
            }
            let x = canvas.w - (21. - 3. * hot) * unit;
            canvas.line((x, mid - 4. * unit), (x + 4. * unit, mid), 1.5 * unit, tone);
            canvas.line((x + 4. * unit, mid), (x, mid + 4. * unit), 1.5 * unit, tone);
        }
        if id == active {
            let mid = canvas.w / 2.;
            let half = p(15) as f32;
            canvas.rounded(
                [
                    mid - half,
                    canvas.h - p(4) as f32,
                    mid + half,
                    canvas.h - 1.,
                ],
                p(2) as f32,
                c.accent,
                c.accent,
            );
        }
        canvas.text(&text, fg, style)
    }) {
        let saved = SaveDC(dc);
        FillRect(
            dc,
            &r,
            theme::background(dc, if filled { fill } else { c.base }),
        );
        SelectObject(dc, FONTS.get()[if strong { 3 } else { 0 }]);
        SetBkMode(dc, TRANSPARENT as _);
        SetTextColor(dc, fg);
        let mut area = r;
        area.left += style.left as i32;
        DrawTextW(
            dc,
            wide(&text).as_ptr(),
            -1,
            &mut area,
            DT_SINGLELINE | style.align | DT_VCENTER | DT_NOPREFIX,
        );
        RestoreDC(dc, saved);
    }
    if d.itemState & ODS_FOCUS != 0
        && SendMessageW(WINDOW.get(), WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
    {
        InflateRect(&mut r, -p(3), -p(3));
        DrawFocusRect(dc, &r);
    }
}
pub(super) unsafe fn update() {
    if !WINDOW.get().is_null() {
        refresh();
    }
}
unsafe fn refresh() {
    if PAGE.get() != BASE {
        return;
    }
    let s = SNAP.lock().unwrap();
    let c = colors();
    let (title, desc, color) = if s.error {
        ("配置需要修改", s.message.as_str(), c.bad)
    } else if s.busy {
        ("正在认证", "等待认证结果并验证外网连接", c.accent)
    } else if s.checking || s.message.is_empty() {
        ("正在检测校园网", "正在检查外网连接", c.accent)
    } else if s.online {
        ("校园网已连接", "外网连接正常", c.ok)
    } else {
        ("尚未连接", s.message.as_str(), c.warn)
    };
    if COLOR.replace(color) != color {
        InvalidateRect(WINDOW.get(), null(), 0);
    }
    set(
        117,
        if s.error {
            "请检查设置"
        } else if s.checking {
            "正在检测…"
        } else if s.busy {
            "正在重新连接…"
        } else if s.profiles.is_some() {
            "后台监控已开启"
        } else {
            "正在读取配置…"
        },
    );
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
    for (name, _) in DEVICES {
        add(DEVICE, name)
    }
    add(DEVICE, "自定义 UA");
    choose(MODE, f.mode);
    let dev = device_index(&f.ua);
    choose(DEVICE, dev);
    set(UA, if dev == CUSTOM { &f.ua } else { "" });
    enable(UA, dev == CUSTOM);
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
unsafe fn form_save() -> Result<bool, &'static str> {
    let ua = match DEVICES.get(choice(DEVICE)) {
        Some((_, ua)) => (*ua).to_owned(),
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
                // Debounce with any matching directory notification.
                *WATCH.lock().unwrap() = (stamp(), true);
                SetTimer(HOST.get(), CONFIG_SETTLE, 300, None);
            }
            reload_form();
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
    motion::stop_slide();
    motion::feedback(false);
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
    if matches!(id, USER | PASS | INTERVAL | TUSER | TPASS | UA)
        && matches!(code, EN_SETFOCUS | EN_KILLFOCUS)
    {
        InvalidateRect(WINDOW.get(), null(), 0);
    }
    if LOADING.get() {
        return;
    }
    if matches!(id, USER | PASS | TUSER | TPASS | INTERVAL | UA) && code == EN_CHANGE
        || matches!(id, NET | TNET | MODE | DEVICE) && code == CBN_SELCHANGE
        || matches!(id, SPLIT | STARTUP) && code == BN_CLICKED
    {
        motion::feedback(false);
        DIRTY.set(true);
        set(ERROR, "");
        if id == SPLIT {
            split_click();
        }
        if id == DEVICE {
            let custom = choice(DEVICE) == CUSTOM;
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
        SETTINGS => switch(FORM),
        BACK => {
            switch(FORM);
            motion::enter(-1);
        }
        ADVANCED => {
            switch(EXTRA);
            motion::enter(1);
        }
        EXIT_APP => {
            PostMessageW(HOST.get(), WM_CLOSE, 0, 0);
        }
        RESTART => {
            PostMessageW(HOST.get(), RESTART_MONITOR, 0, 0);
        }
        CHECK => {
            manual();
            refresh();
        }
        SAVE => {
            motion::feedback(false);
            if save() {
                motion::feedback(true);
            }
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
        theme::sync(h);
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
        WM_TIMER if w == motion::FRAME => motion::frame(false),
        WM_TIMER if w == motion::DONE => {
            if motion::saved() && !DIRTY.get() {
                switch(BASE);
            }
        }

        WM_CLOSE => {
            close();
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            PostMessageW(h, THEME_REFRESH, 0, 0);
            return DefWindowProcW(h, msg, w, l);
        }
        THEME_REFRESH => {
            ink::release();
            theme::sync(h);
        }
        WM_PAINT => theme::surface(h),
        WM_ERASEBKGND => return 1,
        WM_DRAWITEM => {
            if l != 0 {
                paint_button(&*(l as *const DRAWITEMSTRUCT));
            }
            return 1;
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX | WM_CTLCOLORBTN => {
            let c = colors();
            let dc = w as HDC;
            let id = GetDlgCtrlID(l as HWND);
            let field = matches!(id, USER | PASS | INTERVAL | TUSER | TPASS | UA);
            let bg = if matches!(id, ERROR | 117) {
                c.base
            } else if field || msg == WM_CTLCOLOREDIT || msg == WM_CTLCOLORLISTBOX {
                c.field
            } else {
                c.card
            };
            let fg = match id {
                110 => COLOR.get(),
                ERROR => c.bad,
                101..=105 | 116 | 117 => c.dim,
                _ if IsWindowEnabled(l as HWND) == 0 => c.dim,
                _ => c.text,
            };
            SetTextColor(dc, fg);
            return theme::background(dc, bg) as _;
        }
        WM_DPICHANGED => {
            if WINDOW.get() == h && l != 0 {
                motion::stop_slide();
                resize(h, (w & 65535) as u32, Some(*(l as *const RECT)));
            }
        }
        WM_NCDESTROY => {
            motion::reset();
            ink::release();
            WINDOW.set(null_mut());
            PAGE.set(BASE);
            DIRTY.set(false);
            DRAFT.replace(None);
            for f in FONTS.replace([null_mut(); 4]) {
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
    motion::verify();
    set(USER, "test-draft");
    switch(BASE);
    switch(FORM);
    assert_eq!(value(USER), "test-draft");
    for dark in [false, true, false] {
        theme::apply(h, dark);
        assert_eq!(colors().base, if dark { 0x202020 } else { 0xf8f5f3 });
        assert_eq!(value(USER), "test-draft");
        assert!(DIRTY.get());
    }
    let before = colors().base;
    SendMessageW(h, WM_SETTINGCHANGE, 0, 0);
    let mut event: MSG = zeroed();
    assert_ne!(
        PeekMessageW(&mut event, h, THEME_REFRESH, THEME_REFRESH, PM_REMOVE),
        0
    );
    DispatchMessageW(&event);
    assert!(before == colors().base || colors().base == 0x202020);
    assert_eq!(value(USER), "test-draft");
    for (i, (_, ua)) in DEVICES.iter().enumerate() {
        assert_eq!(device_index(ua), i);
    }
    assert_eq!(device_index("custom/1"), CUSTOM);
    assert_eq!(device_index(""), 3);
    assert!(DEVICES[1].1.contains("Windows NT") && DEVICES[2].1.contains("Android"));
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
