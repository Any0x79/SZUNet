//! A private, lazy renderer for the panel thread. DCs stay owned by Win32.
//! Render into opaque physical-pixel rectangles; scale typography exactly once.
use std::cell::RefCell;
use windows::{
    core::{w, Result, PCWSTR},
    Win32::{
        Foundation::{BOOL, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC,
        },
    },
};
use windows_sys::Win32::Foundation::RECT as Bounds;

struct Renderer {
    target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    normal: IDWriteRenderingParams,
    bright: IDWriteRenderingParams,
    ui: PCWSTR,
    mono: PCWSTR,
}
thread_local! {
    static RENDERER: RefCell<Option<Renderer>> = const { RefCell::new(None) };
}
pub(super) fn release() {
    RENDERER.with_borrow_mut(|r| *r = None);
}

fn color(c: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: (c & 255) as f32 / 255.,
        g: ((c >> 8) & 255) as f32 / 255.,
        b: ((c >> 16) & 255) as f32 / 255.,
        a: 1.,
    }
}

impl Renderer {
    unsafe fn new() -> Result<Self> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        })?;
        let brush = target.CreateSolidColorBrush(&color(0), None)?;
        let mut fonts = None;
        write.GetSystemFontCollection(&mut fonts, false)?;
        let installed = |name: PCWSTR| {
            let mut found = BOOL(0);
            if let Some(f) = &fonts {
                let _ = f.FindFamilyName(name, &mut 0, &mut found);
            }
            found.as_bool()
        };
        let ui = if installed(w!("Segoe UI Variable Text")) {
            w!("Segoe UI Variable Text")
        } else {
            w!("Segoe UI")
        };
        let mono = if installed(w!("Cascadia Mono")) {
            w!("Cascadia Mono")
        } else if installed(w!("Cascadia Code")) {
            w!("Cascadia Code")
        } else {
            w!("Consolas")
        };
        let normal = write.CreateRenderingParams()?;
        // Extra contrast is useful on light surfaces but can close the counters
        // of small white glyphs. Retain the system gamma and pixel geometry.
        let bright = write
            .CreateCustomRenderingParams(
                normal.GetGamma(),
                0.,
                normal.GetClearTypeLevel(),
                normal.GetPixelGeometry(),
                normal.GetRenderingMode(),
            )
            .unwrap_or_else(|_| normal.clone());
        Ok(Self {
            target,
            brush,
            write,
            ui,
            mono,
            normal,
            bright,
        })
    }
}

pub(super) struct Canvas<'a> {
    engine: &'a Renderer,
    pub w: f32,
    pub h: f32,
}

// On a failed bind or EndDraw (including lost devices), discard the target.
// The caller paints this frame with GDI instead of hiding controls.
pub(super) unsafe fn paint(
    dc: super::HDC,
    r: Bounds,
    bg: u32,
    draw: impl FnOnce(&Canvas) -> Result<()>,
) -> bool {
    if r.right <= r.left || r.bottom <= r.top {
        return false;
    }
    RENDERER.with(|slot| {
        let Ok(mut state) = slot.try_borrow_mut() else {
            return false;
        };
        if state.is_none() {
            *state = Renderer::new().ok();
        }
        let Some(engine) = state.as_ref() else {
            return false;
        };
        let target = &engine.target;
        let rect = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        if target.BindDC(HDC(dc), &rect).is_err() {
            *state = None;
            return false;
        }
        target.BeginDraw();
        target.Clear(Some(&color(bg)));
        let result = draw(&Canvas {
            engine,
            w: (r.right - r.left) as f32,
            h: (r.bottom - r.top) as f32,
        });
        if target.EndDraw(None, None).is_err() {
            *state = None;
            return false;
        }
        result.is_ok()
    })
}

impl Canvas<'_> {
    pub unsafe fn rounded(&self, bounds: [f32; 4], radius: f32, fill: u32, edge: u32) {
        let [l, t, r, b] = bounds;
        let pad = if edge == fill { 0. } else { 0.5 };
        let rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: l + pad,
                top: t + pad,
                right: r - pad,
                bottom: b - pad,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let e = self.engine;
        e.brush.SetColor(&color(fill));
        e.target.FillRoundedRectangle(&rect, &e.brush);
        if edge != fill {
            e.brush.SetColor(&color(edge));
            e.target.DrawRoundedRectangle(&rect, &e.brush, 1., None);
        }
    }

    pub unsafe fn line(&self, a: (f32, f32), b: (f32, f32), width: f32, fg: u32) {
        let e = self.engine;
        e.brush.SetColor(&color(fg));
        e.target.DrawLine(
            D2D_POINT_2F { x: a.0, y: a.1 },
            D2D_POINT_2F { x: b.0, y: b.1 },
            &e.brush,
            width,
            None,
        );
    }

    pub unsafe fn text(&self, s: &str, fg: u32, style: Style) -> Result<()> {
        if s.is_empty() {
            return Ok(());
        }
        let e = self.engine;
        let family = if style.mono { e.mono } else { e.ui };
        let weight = if style.strong {
            DWRITE_FONT_WEIGHT_SEMI_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let format = e.write.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            style.size,
            w!("zh-CN"),
        )?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetTextAlignment(match style.align {
            super::DT_RIGHT => DWRITE_TEXT_ALIGNMENT_TRAILING,
            super::DT_CENTER => DWRITE_TEXT_ALIGNMENT_CENTER,
            _ => DWRITE_TEXT_ALIGNMENT_LEADING,
        })?;
        if !style.wrap {
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let dots = e.write.CreateEllipsisTrimmingSign(&format)?;
            format.SetTrimming(
                &DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                },
                &dots,
            )?;
        }
        let units: Vec<u16> = s.encode_utf16().collect();
        let layout = e.write.CreateTextLayout(
            &units,
            &format,
            (self.w - style.left - style.right).max(1.),
            self.h,
        )?;
        // Keep Chinese names, punctuation and labels on the same UI typeface.
        let mut start = None;
        for (i, &u) in units.iter().chain([0].iter()).enumerate() {
            if matches!(u,0x3000..=0x30ff | 0x3400..=0x9fff | 0xff00..=0xffef) {
                start.get_or_insert(i);
            } else if let Some(first) = start.take() {
                layout.SetFontFamilyName(
                    w!("Microsoft YaHei UI"),
                    DWRITE_TEXT_RANGE {
                        startPosition: first as u32,
                        length: (i - first) as u32,
                    },
                )?;
            }
        }
        e.brush.SetColor(&color(fg));
        let rgb = color(fg);
        let luminance = rgb.r * 0.2126 + rgb.g * 0.7152 + rgb.b * 0.0722;
        e.target.SetTextRenderingParams(if luminance >= 0.65 {
            &e.bright
        } else {
            &e.normal
        });
        e.target.DrawTextLayout(
            D2D_POINT_2F {
                x: style.left,
                y: 0.,
            },
            &layout,
            &e.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
        );
        Ok(())
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Style {
    pub size: f32,
    pub strong: bool,
    pub mono: bool,
    pub align: u32,
    pub wrap: bool,
    pub left: f32,
    pub right: f32,
}

#[cfg(test)]
#[test]
fn render_both_palettes_at_monitor_scales() {
    use super::*;
    unsafe {
        let screen = GetDC(null_mut());
        let dc = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, 420, 96);
        ReleaseDC(null_mut(), screen);
        assert!(!bitmap.is_null());
        let old = SelectObject(dc, bitmap);
        for scale in [1., 1.25, 1.5, 2.] {
            let r = Bounds {
                left: 0,
                top: 0,
                right: (202. * scale) as i32,
                bottom: (42. * scale) as i32,
            };
            for (bg, fg) in [(0x202020, 0xf2f2f2), (0xffffff, 0x202020)] {
                assert!(paint(dc, r, bg, |canvas| {
                    canvas.text(
                        "高级设置 · 以太网",
                        fg,
                        Style {
                            size: 14. * scale,
                            strong: true,
                            ..Default::default()
                        },
                    )
                }));
                assert_eq!(GetPixel(dc, 0, 0), bg);
                assert!((0..r.bottom).any(|y| (0..r.right).any(|x| GetPixel(dc, x, y) != bg)));
            }
        }
        release();
        assert!(RENDERER.with_borrow(|s| s.is_none()));
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
    }
}
