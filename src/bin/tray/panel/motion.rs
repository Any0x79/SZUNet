//! All animation state lives on the window thread. No ticking in the tray.
use super::*;
use std::time::Instant;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};

pub(super) const FRAME: usize = 2;
pub(super) const DONE: usize = 3;
#[derive(Default, Copy, Clone)]
struct Motion {
    id: i32,
    over: bool,
    down: bool,
    hot: f32,
    inset: f32,
}
thread_local! {
    static BUTTONS:RefCell<Vec<Motion>>=const{RefCell::new(Vec::new())};
    static LAST:Cell<Option<Instant>>=const{Cell::new(None)};
    static SLIDE:Cell<Option<(Instant,i32)>>=const{Cell::new(None)};
    static OFFSET:Cell<i32>=const{Cell::new(0)};
    static SAVED:Cell<bool>=const{Cell::new(false)};
}
pub(super) fn offset() -> i32 {
    OFFSET.get()
}
pub(super) fn saved() -> bool {
    SAVED.get()
}
pub(super) unsafe fn feedback(on: bool) {
    let h = WINDOW.get();
    KillTimer(h, DONE);
    if SAVED.replace(on) != on {
        set(
            SAVE,
            if on {
                "✓ 已应用"
            } else {
                "保存并应用"
            },
        );
        InvalidateRect(item(SAVE), null(), 0);
    }
    if on {
        SetTimer(h, DONE, 1100, None);
    }
}
pub(super) fn state(id: i32) -> (f32, f32) {
    BUTTONS.with_borrow(|v| {
        v.iter()
            .find(|m| m.id == id)
            .map(|m| (m.hot, m.inset))
            .unwrap_or_default()
    })
}
pub(super) fn blend(a: u32, b: u32, t: f32) -> u32 {
    let mut c = 0;
    for shift in [0, 8, 16] {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        c |= ((x + (y - x) * t).round() as u32) << shift;
    }
    c
}
unsafe fn animate() -> bool {
    let mut on = 0i32;
    SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut on as *mut i32).cast(),
        0,
    );
    on != 0 && IsWindowVisible(WINDOW.get()) != 0
}
unsafe fn start() {
    if LAST.get().is_none() {
        LAST.set(Some(Instant::now()));
        SetTimer(WINDOW.get(), FRAME, 15, None);
    }
}
pub(super) unsafe extern "system" fn button(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    sub: usize,
    _: usize,
) -> LRESULT {
    let id = GetDlgCtrlID(h);
    match msg {
        WM_NCDESTROY => {
            RemoveWindowSubclass(h, Some(button), sub);
        }
        WM_MOUSEMOVE | 0x02a3 | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED
        | WM_CANCELMODE | WM_SHOWWINDOW => {
            let changed = BUTTONS.with_borrow_mut(|v| {
                let index = v.iter().position(|m| m.id == id).unwrap_or_else(|| {
                    v.push(Motion {
                        id,
                        ..Motion::default()
                    });
                    v.len() - 1
                });
                let m = &mut v[index];
                let old = (m.over, m.down);
                match msg {
                    WM_MOUSEMOVE => m.over = true,
                    0x02a3 => m.over = false, // WM_MOUSELEAVE
                    WM_LBUTTONDOWN => m.down = true,
                    WM_SHOWWINDOW => {
                        m.over = false;
                        m.down = false;
                    }
                    _ => m.down = false,
                }
                old != (m.over, m.down)
            });
            if changed {
                if msg == WM_MOUSEMOVE {
                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    });
                }
                if animate() {
                    start()
                } else {
                    frame(true)
                }
            }
        }
        _ => {}
    }
    DefSubclassProc(h, msg, w, l)
}
unsafe fn move_page(x: i32) {
    let dx = x - OFFSET.replace(x);
    if dx == 0 {
        return;
    }
    let h = WINDOW.get();
    let dpi = GetDpiForWindow(h);
    let area = RECT {
        left: 0,
        top: px(49, dpi),
        right: px(W, dpi),
        bottom: px(366, dpi),
    };
    // Move only the active page. Header, feedback and footer stay anchored.
    let mut batch = BeginDeferWindowPos(16);
    let mut child = GetWindow(h, GW_CHILD);
    while !child.is_null() && !batch.is_null() {
        let id = GetDlgCtrlID(child);
        if (200..400).contains(&id) && GetWindowLongW(child, GWL_STYLE) as u32 & WS_VISIBLE != 0 {
            let mut r: RECT = zeroed();
            GetWindowRect(child, &mut r);
            MapWindowPoints(null_mut(), h, (&mut r as *mut RECT).cast(), 2);
            batch = DeferWindowPos(
                batch,
                child,
                null_mut(),
                r.left + dx,
                r.top,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        child = GetWindow(child, GW_HWNDNEXT);
    }
    if batch.is_null() || EndDeferWindowPos(batch) == 0 {
        OFFSET.set(0);
        SLIDE.set(None);
        layout(h, dpi);
    }
    InvalidateRect(h, &area, 0);
}
pub(super) unsafe fn stop_slide() {
    SLIDE.set(None);
    move_page(0);
}
pub(super) unsafe fn enter(direction: i32) {
    if !animate() {
        return;
    }
    let start_x = direction * px(11, GetDpiForWindow(WINDOW.get()));
    SLIDE.set(Some((Instant::now(), start_x)));
    move_page(start_x);
    start();
}
fn advance(value: &mut f32, goal: bool, dt: f32) -> bool {
    let target = if goal { 1. } else { 0. };
    *value += (target - *value).clamp(-dt, dt);
    *value != target
}
pub(super) unsafe fn frame(finish: bool) {
    let now = Instant::now();
    let dt = if finish {
        1.
    } else {
        LAST.get()
            .map_or(0., |last| now.duration_since(last).as_secs_f32())
    };
    let mut running = false;
    BUTTONS.with_borrow_mut(|v| {
        for m in v {
            let old = (m.hot, m.inset);
            running |= advance(&mut m.hot, m.over, dt / 0.14);
            running |= advance(&mut m.inset, m.down, dt / 0.10);
            if old != (m.hot, m.inset) {
                InvalidateRect(item(m.id), null(), 0);
            }
        }
    });
    if let Some((at, x)) = SLIDE.get() {
        let t = now.duration_since(at).as_secs_f32() / 0.22;
        if finish || t >= 1. {
            stop_slide()
        } else {
            move_page((x as f32 * (1. - t).powi(3)).round() as i32);
            running = true;
        }
    }
    LAST.set(running.then_some(now));
    if !running {
        KillTimer(WINDOW.get(), FRAME);
    }
}
pub(super) fn reset() {
    LAST.set(None);
    SLIDE.set(None);
    OFFSET.set(0);
    SAVED.set(false);
    BUTTONS.with_borrow_mut(Vec::clear);
}

#[cfg(test)]
pub(super) unsafe fn verify() {
    // Exercise motion even when Windows has reduced motion enabled.
    let bounds = |id| {
        let mut r: RECT = zeroed();
        GetWindowRect(item(id), &mut r);
        (r.left, r.top, r.right, r.bottom)
    };
    let card = bounds(ADVANCED);
    let footer = bounds(SAVE);
    assert!(card.3 < footer.1);
    for direction in [1, -1] {
        SLIDE.set(Some((Instant::now(), direction * 11)));
        move_page(direction * 11);
        assert_eq!(bounds(ADVANCED).0, card.0 + direction * 11);
        assert_eq!(bounds(SAVE), footer);
        frame(true);
        assert_eq!(bounds(ADVANCED), card);
        assert!(LAST.get().is_none());
    }
    let mut t = 0.;
    assert!(advance(&mut t, true, 0.5));
    assert_eq!(t, 0.5);
    assert!(!advance(&mut t, true, 0.5));
    assert!(!advance(&mut t, false, 1.));
    feedback(true);
    assert_eq!(value(SAVE), "✓ 已应用");
    SendMessageW(WINDOW.get(), WM_TIMER, DONE, 0);
    assert_eq!(PAGE.get(), BASE);
    assert_eq!(value(SAVE), "保存并应用");
    switch(FORM);
}
