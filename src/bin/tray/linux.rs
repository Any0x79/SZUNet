//! Linux desktop: egui renders the interface, ksni handles the optional tray.
#[path = "linux/autostart.rs"]
mod autostart;
#[path = "linux/form.rs"]
mod form;
use eframe::egui::*;
use form::*;
use ksni::blocking::TrayMethods;
use std::{
    cell::RefCell,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc,
    },
    thread,
    time::Duration,
};
use szu_net::{
    config::{self, editor::Document},
    linux, status_zh, Activity, Mode, TrayState,
};
enum Event {
    Open,
    Quit,
    TrayLost,
    Status(String, TrayState),
    Checked(String, TrayState),
}

struct Icon(Sender<Event>, TrayState);
fn frames(bytes: &[u8]) -> Vec<IconData> {
    // Each embedded ICO entry contains a PNG at the requested physical size.
    bytes[6..]
        .chunks_exact(16)
        .take(bytes[4] as usize)
        .map(|e| {
            let size = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
            let start = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
            let mut reader = png::Decoder::new(&bytes[start..start + size])
                .read_info()
                .unwrap();
            let mut rgba = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut rgba).unwrap();
            assert_eq!(info.color_type, png::ColorType::Rgba);
            IconData {
                rgba,
                width: info.width,
                height: info.height,
            }
        })
        .collect()
}
fn pixmaps(state: TrayState) -> Vec<ksni::Icon> {
    let data: &[u8] = match state {
        TrayState::Online => include_bytes!("../../online.ico"),
        TrayState::Retry => include_bytes!("../../retry.ico"),
        TrayState::Failed => include_bytes!("../../failed.ico"),
        TrayState::Offline => include_bytes!("../../offline.ico"),
    };
    frames(data)
        .into_iter()
        .map(|p| {
            let width = p.width as i32;
            let height = p.height as i32;
            let mut data = p.rgba;
            for px in data.chunks_exact_mut(4) {
                px.rotate_right(1);
            }
            ksni::Icon {
                width,
                height,
                data,
            }
        })
        .collect()
}
#[test]
fn four_icons() {
    use TrayState::*;
    let colors = [Online, Retry, Failed, Offline].map(|s| {
        let icons = pixmaps(s);
        assert_eq!(icons.len(), 7);
        for i in &icons {
            assert_eq!(i.data.len(), (i.width * i.height * 4) as usize);
        }
        icons[0].data[32..36].to_vec()
    });
    assert_eq!(
        colors
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len(),
        4
    );
}
impl ksni::Tray for Icon {
    fn id(&self) -> String {
        "szu-net".into()
    }
    fn title(&self) -> String {
        format!("SZU Net · {}", self.1.label())
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        pixmaps(self.1)
    }
    fn activate(&mut self, _: i32, _: i32) {
        let _ = self.0.send(Event::Open);
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "打开 SZU Net".into(),
                activate: Box::new(|i: &mut Self| {
                    let _ = i.0.send(Event::Open);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "退出程序".into(),
                activate: Box::new(|i: &mut Self| {
                    let _ = i.0.send(Event::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        let _ = self.0.send(Event::TrayLost);
        false
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    task: thread::JoinHandle<()>,
}
impl Worker {
    fn start(path: PathBuf, tx: Sender<Event>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let task = thread::spawn(move || {
            let profiles = match config::load(&path, None, None) {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(Event::Status(e.into(), TrayState::Offline));
                    return;
                }
            };
            szu_net::run_observed(&profiles, Mode::Monitor, &flag, |_, _| {}, &|a| {
                if flag.load(Ordering::Acquire) {
                    return;
                }
                let state = match &a {
                    Activity::Authenticating => TrayState::Retry,
                    Activity::Finished(m) | Activity::Probe(_, m) => TrayState::from_result(m),
                };
                let text = match a {
                    Activity::Probe(n, m) => format!(
                        "{}\n{}   ·   {}   ·   网关 {}",
                        status_zh(m),
                        n.id,
                        n.ip,
                        n.gateway
                    ),
                    Activity::Authenticating => "正在登录校园网…".into(),
                    Activity::Finished(m) => status_zh(m).into(),
                };
                let _ = tx.send(Event::Status(text, state));
            });
        });
        Self { stop, task }
    }
    fn cancel(&self) {
        self.stop.store(true, Ordering::Release);
    }
}

struct Desktop {
    _guard: std::fs::File,
    path: PathBuf,
    doc: Document,
    form: Form,
    settings: bool,
    startup: autostart::Startup,
    error: String,
    message: String,
    state: TrayState,
    worker: Option<Worker>,
    restart: bool,
    checking: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,
    tray: Option<ksni::blocking::Handle<Icon>>,
    quit: bool,
    hidden: bool,
}
impl Desktop {
    fn new(path: PathBuf) -> Result<Self, &'static str> {
        let guard = linux::monitor_lock(&path)?;
        let doc = Document::open(&path)?;
        let form = Form::new(&doc);
        let ready = config::load(&path, None, None).is_ok();
        let (tx, rx) = channel();
        let tray = None;
        Ok(Self {
            _guard: guard,
            startup: autostart::Startup::new(&path),
            path,
            doc,
            form,
            settings: !ready,
            error: String::new(),
            message: "请填写校园卡账号和密码".into(),
            state: TrayState::Offline,
            worker: None,
            restart: ready,
            checking: false,
            tx,
            rx,
            tray,
            quit: false,
            hidden: false,
        })
    }
    fn refresh(&mut self, ctx: Option<&Context>) {
        let first = if ctx.is_none() {
            self.rx.recv_timeout(Duration::from_millis(250)).ok()
        } else {
            None
        };
        for event in first.into_iter().chain(self.rx.try_iter()) {
            match event {
                Event::Quit => self.quit = true,
                Event::Open | Event::TrayLost => {
                    if matches!(event, Event::TrayLost) {
                        self.tray = None;
                    }
                    self.hidden = false;
                    if let Some(ctx) = ctx {
                        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd(ViewportCommand::Focus);
                    }
                }
                Event::Checked(_, _) | Event::Status(_, _) => {
                    if matches!(event, Event::Checked(..)) {
                        self.checking = false;
                    }
                    let (Event::Checked(text, state) | Event::Status(text, state)) = event else {
                        unreachable!()
                    };
                    self.message = text;
                    if self.state != state {
                        self.state = state;
                        if let Some(handle) = &self.tray {
                            handle.update(move |i| i.1 = state);
                        }
                    }
                }
            }
        }
        if self.restart {
            if let Some(worker) = &self.worker {
                worker.cancel();
                if !worker.task.is_finished() {
                    return;
                }
            }
            self.worker = Some(Worker::start(self.path.clone(), self.tx.clone()));
            self.restart = false;
            self.message = "正在检测网络…".into();
        }
    }
    fn check(&mut self) {
        self.checking = true;
        let path = self.path.clone();
        let tx = self.tx.clone();
        thread::spawn(move || {
            let result = config::load(&path, None, None).and_then(|c| szu_net::check_access(&c));
            let (text, state) = match result {
                Ok((n, m)) => (
                    format!(
                        "{}\n{}   ·   {}   ·   网关 {}",
                        status_zh(m),
                        n.id,
                        n.ip,
                        n.gateway
                    ),
                    TrayState::from_result(m),
                ),
                Err(e) => (
                    if szu_net::no_network(e) {
                        status_zh(e)
                    } else {
                        e
                    }
                    .into(),
                    TrayState::Offline,
                ),
            };
            let _ = tx.send(Event::Checked(text, state));
        });
    }
    fn home(&mut self, ui: &mut Ui) {
        let colors = palette(ui.visuals().dark_mode);
        let accent = match self.state {
            TrayState::Online => colors.accent,
            TrayState::Retry => colors.warning,
            TrayState::Failed => colors.error,
            TrayState::Offline => colors.muted,
        };
        card(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.vertical_centered(|ui| {
                ui.add_space(12.);
                let (r, _) = ui.allocate_exact_size(vec2(104., 104.), Sense::hover());
                let center = r.center();
                for (radius, opacity) in [(50., 0.06), (40., 0.12), (31., 1.)] {
                    ui.painter()
                        .circle_filled(center, radius, accent.gamma_multiply(opacity));
                }
                for (i, h) in [8., 15., 22., 29.].iter().enumerate() {
                    let x = center.x - 15. + i as f32 * 8.;
                    ui.painter().rect_filled(
                        Rect::from_min_size(pos2(x, center.y + 13. - h), vec2(5., *h)),
                        2.,
                        colors.on_accent,
                    );
                }
                ui.label(RichText::new(self.state.label()).size(23.).color(accent));
                ui.label(RichText::new(&self.message).color(colors.muted));
                ui.add_space(12.);
            });
            ui.separator();
            let f = &self.doc.fields;
            ui.horizontal(|ui| {
                ui.label("监控策略");
                ui.strong(["自动选择", "宿舍区", "教学区"][f.mode]);
                ui.separator();
                ui.label(format!("每 {} 秒检测", f.interval));
            });
        });
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) / 2.;
            ui.add_enabled_ui(!self.checking, |ui| {
                if action(
                    ui,
                    if self.checking {
                        "检测中…"
                    } else {
                        "立即检测"
                    },
                    width,
                    true,
                ) {
                    self.check();
                }
            });
            if action(ui, "重新运行", width, false) {
                self.restart = true;
            }
        });
        ui.label(
            RichText::new("立即检测只检查连通性，不提交密码。")
                .size(13.)
                .color(colors.muted),
        );
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        if let Some(w) = &self.worker {
            w.cancel();
        }
    }
}
// Keep the monitor, config lock and form alive between native windows.
// Some tiling compositors ignore the standard request to minimize.
struct Window {
    desktop: Rc<RefCell<Desktop>>,
    unmap: Option<(
        wayland_client::Connection,
        wayland_client::protocol::wl_surface::WlSurface,
    )>,
}

fn wayland_surface(
    frame: &eframe::Frame,
) -> Option<(
    wayland_client::Connection,
    wayland_client::protocol::wl_surface::WlSurface,
)> {
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use wayland_client::{
        backend::{Backend, ObjectId},
        protocol::wl_surface::WlSurface,
        Connection, Proxy,
    };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(window)) = (
        frame.display_handle().ok()?.as_raw(),
        frame.window_handle().ok()?.as_raw(),
    ) else {
        return None;
    };
    // SAFETY: both handles belong to this root window. eframe calls on_exit
    // before dropping the window. Never keep these borrowed proxies in Desktop.
    let (backend, id) = unsafe {
        (
            Backend::from_foreign_display(display.display.as_ptr().cast()),
            ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()).ok()?,
        )
    };
    let connection = Connection::from_backend(backend);
    let surface = WlSurface::from_id(&connection, id).ok()?;
    Some((connection, surface))
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        let mut app = self.desktop.borrow_mut();
        app.draw(ctx);
        if app.hidden && self.unmap.is_none() {
            self.unmap = wayland_surface(frame);
        }
    }
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // winit defers destruction until the next event loop iteration, which
        // can be hours away in tray mode. Unmap after the final buffer swap.
        if let Some((connection, surface)) = self.unmap.take() {
            surface.attach(None, 0, 0);
            surface.commit();
            if let Err(err) = connection.flush() {
                eprintln!("Wayland unmap: {err}");
            }
        }
    }
}
impl Desktop {
    fn draw(&mut self, ctx: &Context) {
        ctx.request_repaint_after(Duration::from_millis(250));
        self.refresh(Some(ctx));
        if self.quit || ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Q)) {
            self.quit = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            // Let the native window close. Keep the monitor only if the
            // user can reopen it from the tray (e.g. niri Mod+Q).
            self.hidden = self.tray.is_some();
            return;
        }
        let colors = palette(ctx.style().visuals.dark_mode);
        TopBottomPanel::bottom("window-actions")
            .frame(
                Frame::new()
                    .fill(colors.card)
                    .inner_margin(Margin::symmetric(22, 13)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (label, tip) = if self.tray.is_some() {
                        ("最小化到托盘", "后台继续监控")
                    } else {
                        ("最小化", "由桌面环境处理")
                    };
                    ui.label(RichText::new(tip).size(13.).color(colors.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if action(ui, "退出程序", 94., false) {
                            self.quit = true;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if action(ui, label, 128., true) {
                            if self.tray.is_some() {
                                self.hidden = true;
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            } else {
                                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            }
                        }
                    });
                });
            });
        CentralPanel::default()
            .frame(Frame::new().fill(colors.paper).inner_margin(22))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(10., 11.);
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .fill(HEADER)
                            .corner_radius(17)
                            .inner_margin(18)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("SZU Net")
                                                .strong()
                                                .size(26.)
                                                .color(Color32::WHITE),
                                        );
                                        ui.label(
                                            RichText::new("深圳大学  /  校园网络")
                                                .size(13.)
                                                .color(Color32::from_rgb(166, 207, 215)),
                                        );
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (r, _) =
                                            ui.allocate_exact_size(vec2(100., 54.), Sense::hover());
                                        // Mirror the envelope so both ends taper to the same height.
                                        for i in 0..=18 {
                                            let x = i as f32 - 9.;
                                            let h = 5.
                                                + (x * std::f32::consts::PI / 6.).cos().abs() * 16.;
                                            let c = r.center() + vec2(x * 5., 0.);
                                            ui.painter().line_segment(
                                                [c - vec2(0., h), c + vec2(0., h)],
                                                Stroke::new(
                                                    2.5_f32,
                                                    Color32::from_rgb(95, 219, 195),
                                                ),
                                            );
                                        }
                                    });
                                });
                            });
                        ui.horizontal(|ui| {
                            let width = (ui.available_width() - 10.) / 2.;
                            if action(ui, "运行状态", width, !self.settings) {
                                self.settings = false;
                            }
                            if action(ui, "账号设置", width, self.settings) {
                                self.startup.refresh();
                                self.settings = true;
                            }
                        });
                        if self.settings {
                            ui.horizontal(|ui| {
                                let enabled = self.startup.enabled;
                                if action(
                                    ui,
                                    if enabled {
                                        "关闭开机自启动"
                                    } else {
                                        "开启开机自启动"
                                    },
                                    150.,
                                    enabled,
                                ) {
                                    self.startup.toggle();
                                }
                                ui.label(
                                    RichText::new(if self.startup.enabled {
                                        "已开启 · 登录桌面后启动"
                                    } else {
                                        "已关闭 · 仅当前用户"
                                    })
                                    .size(13.)
                                    .color(colors.muted),
                                );
                            });
                            if !self.startup.notice.is_empty() {
                                ui.colored_label(colors.error, self.startup.notice);
                            }
                            if self.form.show(ui, &self.doc) {
                                match self.form.save(&self.doc, &self.path) {
                                    Ok(doc) => {
                                        self.form = Form::new(&doc);
                                        self.doc = doc;
                                        self.error.clear();
                                        self.settings = false;
                                        self.restart = true;
                                    }
                                    Err(e) => self.error = e.into(),
                                }
                            }
                            if !self.error.is_empty() {
                                ui.colored_label(colors.error, &self.error);
                            }
                        } else {
                            self.home(ui);
                        }
                    });
            });
    }
}
// Some Wayland compositors do not supply a theme to winit.
fn desktop_theme() -> Theme {
    let preference = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "color-scheme"])
        .output();
    match preference {
        Ok(output) if output.status.success() && output.stdout.trim_ascii() == b"'prefer-dark'" => {
            Theme::Dark
        }
        _ => Theme::Light,
    }
}

fn configure_theme(ctx: &Context, fallback: Theme) {
    ctx.options_mut(|o| o.fallback_theme = fallback);
    ctx.set_theme(ThemePreference::System);
    ctx.all_styles_mut(|style| {
        for id in [TextStyle::Body, TextStyle::Button] {
            style.text_styles.insert(id, FontId::proportional(15.));
        }
        let v = &mut style.visuals;
        let colors = palette(v.dark_mode);
        v.widgets.noninteractive.fg_stroke.color = colors.ink;
        v.extreme_bg_color = colors.paper;
        v.window_fill = colors.card;
        v.panel_fill = colors.card;
        v.selection.bg_fill = if v.dark_mode {
            Color32::from_rgb(20, 88, 87)
        } else {
            Color32::from_rgb(144, 219, 207)
        };
        v.selection.stroke.color = colors.ink;
        v.hyperlink_color = colors.accent;
    });
}

#[test]
fn system_theme_overrides_fallback() {
    let ctx = Context::default();
    configure_theme(&ctx, Theme::Dark);
    for theme in [None, Some(Theme::Light), Some(Theme::Dark)] {
        let _ = ctx.run(
            RawInput {
                system_theme: theme,
                ..Default::default()
            },
            |ctx| {
                let dark = theme != Some(Theme::Light);
                let style = ctx.style();
                assert_eq!(style.visuals.dark_mode, dark);
                assert_eq!(style.visuals.extreme_bg_color, palette(dark).paper);
                assert_eq!(style.visuals.window_fill, palette(dark).card);
            },
        );
    }
}

fn launch(to_tray: bool) -> Result<(), String> {
    let mut app = Desktop::new(linux::config_path()?)?;
    // The desktop panel can start a few seconds after XDG autostart.
    let register = || Icon(app.tx.clone(), TrayState::Offline).spawn().ok();
    app.tray = register();
    if to_tray {
        for _ in 0..10 {
            if app.tray.is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(500));
            app.tray = register();
        }
        app.hidden = app.tray.is_some();
    }
    let state = Rc::new(RefCell::new(app));
    loop {
        {
            let mut app = state.borrow_mut();
            while app.hidden && !app.quit {
                app.refresh(None);
            }
            if app.quit {
                return Ok(());
            }
        }
        let window = Window {
            desktop: state.clone(),
            unmap: None,
        };
        let icon = frames(include_bytes!("../../tray.ico")).pop().unwrap();
        let options = eframe::NativeOptions {
            run_and_return: true,
            viewport: ViewportBuilder::default()
                .with_inner_size([556., 750.])
                .with_min_inner_size([440., 440.])
                .with_icon(icon),
            ..Default::default()
        };
        eframe::run_native(
            "SZU Net",
            options,
            Box::new(move |cc| {
                let mut fonts = FontDefinitions::default();
                fonts.font_data.insert(
                    "campus".into(),
                    FontData::from_static(include_bytes!("linux/campus.otf")).into(),
                );
                for family in fonts.families.values_mut() {
                    family.push("campus".into());
                }
                cc.egui_ctx.set_fonts(fonts);
                configure_theme(&cc.egui_ctx, desktop_theme());
                Ok(Box::new(window))
            }),
        )
        .map_err(|e| e.to_string())?;
        if !state.borrow().hidden {
            return Ok(());
        }
    }
}
pub fn start() {
    let to_tray = match std::env::args().nth(1).as_deref() {
        Some("--help" | "-h") => {
            println!("szu-net-tray  Linux 桌面版（egui / OpenGL）\n--tray  启动到托盘，无托盘时打开窗口\n关闭窗口（Mod+Q）收进托盘，无托盘时退出；Ctrl+Q 退出程序\n开机自启动：账号设置 → 登录桌面后启动\n配置：$XDG_CONFIG_HOME/szu-net/config.ini，默认 ~/.config/szu-net/config.ini");
            return;
        }
        Some("--font-license") => {
            println!("{}", include_str!("linux/OFL.txt"));
            return;
        }
        Some("--tray") => true,
        None => false,
        Some(_) => {
            eprintln!("请使用 szu-net-tray --help");
            std::process::exit(2);
        }
    };
    if let Err(e) = launch(to_tray) {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
