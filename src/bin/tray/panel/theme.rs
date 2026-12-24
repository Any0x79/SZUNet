//! Colors follow the user's Windows app theme. No writes to the registry.
use super::*;
use windows_sys::Win32::{
    Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    },
    UI::{
        Controls::{GetComboBoxInfo, SetWindowTheme, COMBOBOXINFO},
        Input::KeyboardAndMouse::GetFocus,
    },
};
#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub base: u32,
    pub card: u32,
    pub field: u32,
    pub stroke: u32,
    pub text: u32,
    pub dim: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub pressed: u32,
    pub ok: u32,
    pub warn: u32,
    pub bad: u32,
    pub violet: u32,
}
const fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}
const DARK: Colors = Colors {
    base: rgb(0x202020),
    card: rgb(0x282828),
    field: rgb(0x333333),
    stroke: rgb(0x414141),
    text: rgb(0xf2f3f6),
    dim: rgb(0xb2b7c5),
    accent: rgb(0x47cfff),
    on_accent: rgb(0x102633),
    pressed: rgb(0x38add6),
    ok: rgb(0x60df99),
    warn: rgb(0xffc353),
    bad: rgb(0xff9090),
    violet: rgb(0xb7a4ff),
};
const LIGHT: Colors = Colors {
    base: rgb(0xf3f5f8),
    card: rgb(0xffffff),
    field: rgb(0xf5f7fa),
    stroke: rgb(0xdfe3e9),
    text: rgb(0x182230),
    dim: rgb(0x556172),
    accent: rgb(0x006e9c),
    on_accent: rgb(0xffffff),
    pressed: rgb(0x005a83),
    ok: rgb(0x107445),
    warn: rgb(0xa7600a),
    bad: rgb(0xba293b),
    violet: rgb(0x7254c4),
};
thread_local! {static NIGHT:Cell<bool>=const{Cell::new(false)};}
pub(super) fn colors() -> Colors {
    if NIGHT.get() {
        DARK
    } else {
        LIGHT
    }
}
fn system_dark() -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|k| k.get_value::<u32, _>("AppsUseLightTheme"))
        .unwrap_or(1)
        == 0
}
pub(super) unsafe fn sync(h: HWND) {
    apply(h, system_dark());
}
pub(super) unsafe fn apply(h: HWND, dark: bool) {
    NIGHT.set(dark);
    let c = colors();
    for (attr, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark)),
        (DWMWA_CAPTION_COLOR, c.base),
        (DWMWA_TEXT_COLOR, c.text),
    ] {
        DwmSetWindowAttribute(h, attr as _, (&value as *const u32).cast(), 4);
    }
    let style = if dark {
        w!("DarkMode_Explorer")
    } else {
        null()
    };
    for id in [MODE, DEVICE, NET, TNET] {
        let mut info: COMBOBOXINFO = zeroed();
        info.cbSize = std::mem::size_of_val(&info) as _;
        if GetComboBoxInfo(item(id), &mut info) != 0 && !info.hwndList.is_null() {
            SetWindowTheme(info.hwndList, style, null());
        }
    }
    refresh();
    RedrawWindow(
        h,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN,
    );
}
pub(super) unsafe fn background(dc: HDC, color: u32) -> HBRUSH {
    SetBkColor(dc, color);
    SetDCBrushColor(dc, color);
    GetStockObject(DC_BRUSH)
}
unsafe fn shape(dc: HDC, r: RECT, fill: u32, line: u32, diameter: i32) {
    let pen = SelectObject(dc, GetStockObject(DC_PEN));
    let brush = SelectObject(dc, GetStockObject(DC_BRUSH));
    SetDCBrushColor(dc, fill);
    SetDCPenColor(dc, line);
    RoundRect(dc, r.left, r.top, r.right, r.bottom, diameter, diameter);
    SelectObject(dc, brush);
    SelectObject(dc, pen);
}
pub(super) unsafe fn surface(h: HWND) {
    let mut ps = zeroed();
    let dc = BeginPaint(h, &mut ps);
    let dpi = GetDpiForWindow(h);
    let p = |n| px(n, dpi);
    let c = colors();
    let rect = |x, y, w, ht| RECT {
        left: p(x),
        top: p(y),
        right: p(x + w),
        bottom: p(y + ht),
    };
    FillRect(dc, &ps.rcPaint, background(dc, c.base));
    FillRect(dc, &rect(0, 47, W, 1), background(dc, c.stroke));
    let card = |x, y, w, ht| shape(dc, rect(x, y, w, ht), c.card, c.stroke, p(15));
    let dot = |x, y, r, color| shape(dc, rect(x, y, r, r), color, color, p(r));
    if PAGE.get() == BASE {
        card(12, 59, 364, 84);
        dot(30, 83, 11, COLOR.get());
        card(12, 152, 178, 76);
        card(198, 152, 178, 76);
        dot(26, 168, 7, c.accent);
        dot(212, 168, 7, c.violet);
        card(12, 237, 364, 113);
        for y in [274, 311] {
            FillRect(dc, &rect(26, y, 336, 1), background(dc, c.stroke));
        }
    } else {
        if PAGE.get() == FORM {
            card(12, 57, 364, 96);
            card(12, 159, 364, 150);
        } else {
            card(12, 88, 364, 119);
            card(12, 211, 364, 124);
        }
        for id in [USER, PASS, INTERVAL, TUSER, TPASS, UA] {
            let ctrl = item(id);
            if GetWindowLongW(ctrl, GWL_STYLE) as u32 & WS_VISIBLE == 0 {
                continue;
            }
            let mut r: RECT = zeroed();
            GetWindowRect(ctrl, &mut r);
            MapWindowPoints(null_mut(), h, (&mut r as *mut RECT).cast(), 2);
            InflateRect(&mut r, p(4), p(4));
            let active = GetFocus() == ctrl;
            shape(
                dc,
                r,
                c.field,
                if active { c.accent } else { c.stroke },
                p(9),
            );
        }
    }
    EndPaint(h, &ps);
}
// Keep native control behavior, including accessible state, keyboard and popup list.
// Draw the collapsed combo face and the checkmark in the current palette.
pub(super) unsafe extern "system" fn face(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match msg {
        WM_PAINT | WM_PRINTCLIENT => {
            let mut ps = zeroed();
            let dc = if msg == WM_PAINT {
                BeginPaint(h, &mut ps)
            } else {
                w as HDC
            };
            if !dc.is_null() {
                draw_face(h, dc);
            }
            if msg == WM_PAINT {
                EndPaint(h, &ps);
            }
            0
        }
        WM_ERASEBKGND => 1,
        WM_NCDESTROY => {
            RemoveWindowSubclass(h, Some(face), 1);
            DefSubclassProc(h, msg, w, l)
        }
        WM_SETFOCUS | WM_KILLFOCUS | BM_SETCHECK | CB_SETCURSEL | CB_SHOWDROPDOWN | WM_ENABLE
        | WM_LBUTTONUP | WM_KEYUP => {
            let r = DefSubclassProc(h, msg, w, l);
            InvalidateRect(h, null(), 0);
            r
        }
        _ => DefSubclassProc(h, msg, w, l),
    }
}
unsafe fn draw_face(h: HWND, dc: HDC) {
    let mut r: RECT = zeroed();
    GetClientRect(h, &mut r);
    let c = colors();
    let id = GetDlgCtrlID(h);
    let p = |n| px(n, GetDpiForWindow(h));
    let active = GetFocus() == h;
    let check = matches!(id, STARTUP | SPLIT);
    let mid = r.bottom / 2;
    let saved = SaveDC(dc);
    FillRect(dc, &r, background(dc, c.card));
    let checked = check && SendMessageW(h, BM_GETCHECK, 0, 0) == 1;
    let fill = if checked { c.accent } else { c.field };
    let edge = if checked || active {
        c.accent
    } else if check {
        c.dim
    } else {
        c.stroke
    };
    let mut frame = r;
    if check {
        frame.top = mid - p(8);
        frame.bottom = mid + p(8);
        frame.right = p(16);
    }
    shape(dc, frame, fill, edge, p(7));
    let pen = CreatePen(PS_SOLID, p(2), if checked { c.on_accent } else { c.dim });
    let old = SelectObject(dc, pen);
    if check {
        if checked {
            MoveToEx(dc, p(3), mid, null_mut());
            LineTo(dc, p(7), mid + p(4));
            LineTo(dc, p(13), mid - p(4));
        }
        r.left = p(25);
        if active
            && SendMessageW(WINDOW.get(), WM_QUERYUISTATE, 0, 0) & UISF_HIDEFOCUS as isize == 0
        {
            DrawFocusRect(dc, &r);
        }
    } else {
        let x = r.right - p(15);
        MoveToEx(dc, x - p(4), mid - p(2), null_mut());
        LineTo(dc, x, mid + p(2));
        LineTo(dc, x + p(4), mid - p(2));
        r.left = p(9);
        r.right -= p(27);
    }
    SelectObject(dc, old);
    DeleteObject(pen);
    SelectObject(dc, FONTS.get()[0]);
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(
        dc,
        if IsWindowEnabled(h) != 0 {
            c.text
        } else {
            c.dim
        },
    );
    let s = wide(&value(id));
    DrawTextW(
        dc,
        s.as_ptr(),
        -1,
        &mut r,
        DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    RestoreDC(dc, saved);
}

// Native cue banners can be illegible on a dark edit background.
// Never inspect the password contents or replace native input/selection drawing.
pub(super) unsafe extern "system" fn hint(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _data: usize,
) -> LRESULT {
    use windows_sys::Win32::UI::Controls::EM_GETCUEBANNER;
    if msg == WM_NCDESTROY {
        RemoveWindowSubclass(h, Some(hint), id);
    }
    if !matches!(msg, WM_PAINT | WM_PRINTCLIENT) || GetFocus() == h || GetWindowTextLengthW(h) != 0
    {
        return DefSubclassProc(h, msg, w, l);
    }
    let mut text = [0u16; 96];
    if SendMessageW(h, EM_GETCUEBANNER, text.as_mut_ptr() as _, text.len() as _) == 0 {
        return DefSubclassProc(h, msg, w, l);
    }
    let mut ps = zeroed();
    let dc = if msg == WM_PAINT {
        BeginPaint(h, &mut ps)
    } else {
        w as HDC
    };
    if !dc.is_null() {
        let saved = SaveDC(dc);
        let c = colors();
        let mut r: RECT = zeroed();
        GetClientRect(h, &mut r);
        FillRect(dc, &r, background(dc, c.field));
        SelectObject(dc, FONTS.get()[0]);
        SetTextColor(dc, c.dim);
        r.left += px(6, GetDpiForWindow(h));
        DrawTextW(
            dc,
            text.as_ptr(),
            -1,
            &mut r,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        RestoreDC(dc, saved);
    }
    if msg == WM_PAINT {
        EndPaint(h, &ps);
    }
    0
}
