//! Linux desktop: egui renders the interface, ksni handles the optional tray.
#[path = "linux/autostart.rs"]
mod autostart;
#[path = "linux/form.rs"]
mod form;
use autostart::Shortcut;
use egui::*;
use form::*;
use ksni::blocking::TrayMethods;
use std::{
    os::unix::{fs::FileTypeExt, net::UnixDatagram},
    path::{Path, PathBuf},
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
    startup: Shortcut,
    menu: Option<Shortcut>,
    activation: Option<UnixDatagram>,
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
            startup: Shortcut::startup(&path),
            menu: Shortcut::menu(),
            activation: listen_for_open(&path).ok(),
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
    fn refresh(&mut self, ctx: Option<&Context>) -> bool {
        let mut changed = false;
        if let Some(socket) = &self.activation {
            let mut msg = [0; 5];
            if socket.recv(&mut msg).ok() == Some(4) && &msg[..4] == b"open" {
                let _ = self.tx.send(Event::Open);
            }
        }
        for event in self.rx.try_iter() {
            changed = true;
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
                    return changed;
                }
            }
            self.worker = Some(Worker::start(self.path.clone(), self.tx.clone()));
            self.restart = false;
            self.message = "正在检测网络…".into();
            changed = true;
        }
        changed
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
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        if self.activation.is_some() {
            remove_socket(&self.path.with_extension("open.sock"));
        }
        if let Some(w) = &self.worker {
            w.cancel();
        }
    }
}
// Return unused pages after the transient allocations of window creation
// and destruction, never on the regular repaint timer.
fn release_idle_pages() {
    #[cfg(target_env = "gnu")]
    // SAFETY: glibc's thread-safe malloc_trim takes no pointers.
    unsafe {
        libc::malloc_trim(0);
    }
}

use egui_software_backend::{BufferMutRef, ColorFieldOrder, EguiSoftwareRender};
use std::{num::NonZeroU32, time::Instant};
use winit::{
    application::ApplicationHandler,
    event::WindowEvent,
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle},
    window::{Window, WindowId},
};

type ResultBox<T> = Result<T, Box<dyn std::error::Error>>;

// Drop the surface, rasterizer, fonts and window together when entering the tray.
struct View {
    surface: softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>,
    window: Rc<Window>,
    input: egui_winit::State,
    ctx: Context,
    painter: EguiSoftwareRender,
    repaint: Option<Instant>,
}
impl View {
    fn new(el: &ActiveEventLoop) -> ResultBox<Self> {
        let icon = frames(include_bytes!("../../tray.ico")).pop().unwrap();
        let icon = winit::window::Icon::from_rgba(icon.rgba, icon.width, icon.height)?;
        let window = Rc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title("SZU Net")
                    .with_window_icon(Some(icon))
                    .with_inner_size(winit::dpi::LogicalSize::new(556., 750.))
                    .with_min_inner_size(winit::dpi::LogicalSize::new(440., 440.)),
            )?,
        );
        let display = softbuffer::Context::new(el.owned_display_handle())?;
        let surface = softbuffer::Surface::new(&display, window.clone())?;
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        fonts.font_data.insert(
            "campus".into(),
            FontData::from_static(include_bytes!("linux/campus.otf")).into(),
        );
        for family in fonts.families.values_mut() {
            family.push("campus".into());
        }
        ctx.set_fonts(fonts);
        configure_theme(&ctx, desktop_theme());
        let input = egui_winit::State::new(
            ctx.clone(),
            ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(2048),
        );
        window.request_redraw();
        Ok(Self {
            surface,
            window,
            input,
            ctx,
            repaint: None,
            painter: EguiSoftwareRender::new(ColorFieldOrder::Bgra).with_caching(false),
        })
    }
    fn paint(&mut self, app: &mut Desktop) -> ResultBox<Duration> {
        let size = self.window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return Ok(TICK);
        };
        let raw = self.input.take_egui_input(&self.window);
        let out = self.ctx.run_ui(raw, |ui| app.draw(ui));
        if app.quit || app.hidden {
            return Ok(TICK);
        }
        self.input
            .handle_platform_output(&self.window, out.platform_output);
        let root = &out.viewport_output[&ViewportId::ROOT];
        for cmd in &root.commands {
            match cmd {
                ViewportCommand::Minimized(v) => self.window.set_minimized(*v),
                ViewportCommand::Focus => self.window.focus_window(),
                _ => {}
            }
        }
        let meshes = self.ctx.tessellate(out.shapes, out.pixels_per_point);
        self.surface.resize(w, h)?;
        let mut buf = self.surface.buffer_mut()?;
        buf.fill(0);
        self.painter.render(
            &mut BufferMutRef::new(
                bytemuck::cast_slice_mut(&mut buf),
                size.width as usize,
                size.height as usize,
            ),
            &meshes,
            &out.textures_delta,
            out.pixels_per_point,
        );
        self.window.pre_present_notify();
        buf.present()?;
        if self.ctx.cumulative_pass_nr() == 2 {
            release_idle_pages();
        }
        Ok(root.repaint_delay)
    }
}
const TICK: Duration = Duration::from_millis(250);
struct Shell {
    app: Desktop,
    view: Option<View>,
    next: Instant,
    error: Option<String>,
}
impl Shell {
    fn open(&mut self, el: &ActiveEventLoop) {
        match View::new(el) {
            Ok(view) => self.view = Some(view),
            Err(e) => {
                self.error = Some(e.to_string());
                el.exit();
            }
        }
    }
}
impl ApplicationHandler for Shell {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.view.is_none() && !self.app.hidden {
            self.open(el);
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(view) = self.view.as_mut().filter(|v| v.window.id() == id) else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => {
                self.app.hidden = self.app.tray.is_some();
                self.app.quit = !self.app.hidden;
            }
            WindowEvent::RedrawRequested => match view.paint(&mut self.app) {
                Ok(delay) => {
                    let now = Instant::now();
                    view.repaint = now.checked_add(delay);
                    self.next = now + delay.min(TICK);
                }
                Err(e) => {
                    self.error = Some(e.to_string());
                    el.exit();
                }
            },
            _ => {
                if view.input.on_window_event(&view.window, &event).repaint {
                    view.window.request_redraw();
                }
            }
        }
        if self.app.quit {
            el.exit();
        } else if self.app.hidden {
            self.view = None;
            release_idle_pages();
            self.next = Instant::now() + TICK;
        }
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if el.exiting() {
            return;
        }
        if Instant::now() >= self.next {
            self.next = Instant::now() + TICK;
            if let Some(view) = &self.view {
                // Poll worker messages without rasterizing an unchanged window.
                let changed = self.app.refresh(Some(&view.ctx));
                if self.app.quit {
                    el.exit();
                } else if changed || view.repaint.is_some_and(|at| at <= Instant::now()) {
                    view.window.request_redraw();
                } else if let Some(at) = view.repaint {
                    self.next = self.next.min(at);
                }
            } else {
                self.app.refresh(None);
                if self.app.quit {
                    el.exit();
                } else if !self.app.hidden {
                    self.open(el);
                }
            }
        }
        el.set_control_flow(ControlFlow::WaitUntil(self.next));
    }
}
fn wave_height(x: f32, elapsed: f32) -> f32 {
    let envelope = (x * std::f32::consts::PI / 6.).cos().abs();
    let fade = (1. - elapsed / 1.8).clamp(0., 1.);
    let pulse = (elapsed * 10. - x.abs() * 0.72).sin();
    5. + envelope * (16. + 5. * fade * pulse)
}

#[test]
fn wave_moves_then_settles() {
    assert_ne!(wave_height(0., 0.), wave_height(0., 0.15));
    for x in 0..=9 {
        let x = x as f32;
        assert_eq!(wave_height(x, 0.4), wave_height(-x, 0.4));
        assert_eq!(wave_height(x, 1.8), wave_height(x, 4.));
    }
}

impl Desktop {
    fn draw(&mut self, root: &mut Ui) {
        let ctx = &root.ctx().clone();
        self.refresh(Some(ctx));
        if self.quit || ctx.input_mut(|i| i.consume_key(Modifiers::CTRL, Key::Q)) {
            self.quit = true;
            return;
        }
        let colors = palette(ctx.global_style().visuals.dark_mode);
        Panel::bottom("page-actions")
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(colors.card)
                    .inner_margin(Margin::symmetric(22, 13)),
            )
            .show_inside(root, |ui| {
                if self.settings && !self.error.is_empty() {
                    ui.colored_label(colors.error, &self.error);
                }
                ui.horizontal(|ui| {
                    if self.settings {
                        let dot = match self.state {
                            TrayState::Online => colors.accent,
                            TrayState::Retry => colors.warning,
                            TrayState::Failed => colors.error,
                            TrayState::Offline => colors.muted,
                        };
                        let (r, _) = ui.allocate_exact_size(vec2(8., 38.), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4., dot);
                        ui.label(
                            RichText::new(self.state.label())
                                .size(13.)
                                .color(colors.muted),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.settings {
                            if action(ui, "保存并应用", 136., true) {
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
                        } else {
                            ui.add_enabled_ui(!self.checking, |ui| {
                                if action(
                                    ui,
                                    if self.checking {
                                        "检测中…"
                                    } else {
                                        "立即检测"
                                    },
                                    112.,
                                    true,
                                ) {
                                    self.check();
                                }
                            });
                            if action(ui, "重新运行", 96., false) {
                                self.restart = true;
                            }
                        }
                    });
                });
            });
        CentralPanel::default()
            .frame(Frame::new().fill(colors.paper).inner_margin(22))
            .show_inside(root, |ui| {
                ui.spacing_mut().item_spacing = vec2(10., 11.);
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
                                let (r, response) =
                                    ui.allocate_exact_size(vec2(100., 54.), Sense::hover());
                                let now = ui.input(|i| i.time);
                                let trigger =
                                    (self.settings, response.hovered(), self.state.label());
                                let key = response.id.with("wave");
                                let elapsed = ui.data_mut(|data| {
                                    let (previous, start) =
                                        data.get_temp(key).unwrap_or((trigger, now));
                                    let start = if previous != trigger { now } else { start };
                                    data.insert_temp(key, (trigger, start));
                                    (now - start) as f32
                                });
                                // Brief bursts only: don't keep the CPU rasterizer awake at rest.
                                if elapsed < 1.8 && ui.is_rect_visible(r) {
                                    ui.ctx().request_repaint_after(Duration::from_millis(33));
                                }
                                for i in 0..=18 {
                                    let x = i as f32 - 9.;
                                    let h = wave_height(x, elapsed);
                                    let c = r.center() + vec2(x * 5., 0.);
                                    ui.painter().line_segment(
                                        [c - vec2(0., h), c + vec2(0., h)],
                                        Stroke::new(2.5_f32, Color32::from_rgb(95, 219, 195)),
                                    );
                                }
                            });
                        });
                    });
                ui.horizontal(|ui| {
                    // Keep the navigation and both window actions on one row at 440 pt.
                    let compact = ui.available_width() < 460.;
                    let tab_width = if compact { 74. } else { 88. };
                    ui.spacing_mut().item_spacing.x = if compact { 6. } else { 10. };
                    for (settings, label) in [(false, "运行状态"), (true, "账号设置")] {
                        let active = self.settings == settings;
                        let text = RichText::new(label).size(16.).color(if active {
                            colors.accent
                        } else {
                            colors.muted
                        });
                        let tab = ui.add_sized(
                            [tab_width, 38.],
                            Button::new(text).frame(false).selected(active),
                        );
                        if active {
                            ui.painter().hline(
                                tab.rect.x_range(),
                                tab.rect.bottom(),
                                Stroke::new(2.0_f32, colors.accent),
                            );
                        }
                        if tab.clicked() {
                            self.settings = settings;
                            if settings {
                                self.startup.refresh();
                                if let Some(menu) = &mut self.menu {
                                    menu.refresh();
                                }
                            }
                        }
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if styled_action(
                            ui,
                            "退出程序",
                            if compact { 82. } else { 96. },
                            ActionStyle::Exit,
                        ) {
                            self.quit = true;
                        }
                        let label = if self.tray.is_some() {
                            "最小化到托盘"
                        } else {
                            "最小化"
                        };
                        if styled_action(
                            ui,
                            label,
                            if compact { 134. } else { 148. },
                            ActionStyle::Minimize,
                        ) {
                            if self.tray.is_some() {
                                self.hidden = true;
                            } else {
                                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            }
                        }
                    });
                });
                ScrollArea::vertical()
                    .id_salt(("page", self.settings))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.settings {
                            self.form.show(ui, &self.doc);
                            card(ui).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                shortcut_row(
                                    ui,
                                    &mut self.startup,
                                    "开机自启动",
                                    "已开启 · 登录桌面后启动",
                                );
                                ui.separator();
                                if let Some(menu) = &mut self.menu {
                                    shortcut_row(ui, menu, "加入应用菜单", "已开启 · 仅当前用户");
                                } else {
                                    ui.colored_label(colors.error, "无法读取应用菜单目录");
                                }
                            });
                        } else {
                            self.home(ui);
                        }
                    });
            });
    }
}
fn shortcut_row(ui: &mut Ui, shortcut: &mut Shortcut, label: &str, on: &str) {
    let colors = palette(ui.visuals().dark_mode);
    ui.horizontal(|ui| {
        let mut enabled = shortcut.enabled;
        if ui.checkbox(&mut enabled, label).changed() {
            shortcut.toggle();
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let status = if shortcut.enabled {
                on
            } else if shortcut.is_startup() {
                "开启后复制到 ~/.local/bin/"
            } else {
                "已关闭 · 仅当前用户"
            };
            ui.label(RichText::new(status).size(13.).color(colors.muted));
        });
    });
    if !shortcut.notice.is_empty() {
        ui.colored_label(colors.error, shortcut.notice);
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
        let _ = ctx.run_ui(
            RawInput {
                system_theme: theme,
                ..Default::default()
            },
            |ui| {
                let ctx = ui.ctx();
                let dark = theme != Some(Theme::Light);
                let style = ctx.global_style();
                assert_eq!(style.visuals.dark_mode, dark);
                assert_eq!(style.visuals.extreme_bg_color, palette(dark).paper);
                assert_eq!(style.visuals.window_fill, palette(dark).card);
            },
        );
    }
}

// The monitor lock is held while creating and removing this per-config socket.
// A launcher click may only ask the existing tray to show its window.
fn remove_socket(path: &Path) {
    if path
        .symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket())
    {
        let _ = std::fs::remove_file(path);
    }
}
fn listen_for_open(config: &Path) -> std::io::Result<UnixDatagram> {
    let path = config.with_extension("open.sock");
    remove_socket(&path);
    let socket = UnixDatagram::bind(path)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}
fn request_open(config: &Path) -> std::io::Result<()> {
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(b"open", config.with_extension("open.sock"))?;
    Ok(())
}

#[test]
fn menu_reopens_running_tray() {
    let dir = std::env::temp_dir().join(format!("szu-open-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("config.ini");
    let mut app = Desktop::new(path.clone()).unwrap();
    app.hidden = true;
    assert!(Desktop::new(path.clone()).is_err());
    request_open(&path).unwrap();
    assert!(app.refresh(None));
    assert!(!app.hidden && app.worker.is_none());
    drop(app);
    let socket = path.with_extension("open.sock");
    assert!(!socket.exists());
    std::fs::write(&socket, "unmanaged").unwrap();
    // Check the socket conflict directly, without reacquiring the monitor lock.
    assert!(listen_for_open(&path).is_err());
    assert_eq!(std::fs::read_to_string(socket).unwrap(), "unmanaged");
    std::fs::remove_dir_all(dir).unwrap();
}

fn launch(to_tray: bool) -> Result<(), String> {
    let path = linux::config_path()?;
    let mut app = match Desktop::new(path.clone()) {
        Ok(app) => app,
        Err(_) if !to_tray && request_open(&path).is_ok() => return Ok(()),
        Err(e) => return Err(e.into()),
    };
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
    // Avoid connecting to the display until the first activation.
    while app.hidden && !app.quit {
        app.refresh(None);
        if app.hidden && !app.quit {
            thread::sleep(TICK);
        }
    }
    if app.quit {
        return Ok(());
    }
    let el = EventLoop::new().map_err(|e| e.to_string())?;
    let mut shell = Shell {
        app,
        view: None,
        next: Instant::now(),
        error: None,
    };
    el.run_app(&mut shell).map_err(|e| e.to_string())?;
    shell.error.map_or(Ok(()), Err)
}
pub fn start() {
    let to_tray = match std::env::args().nth(1).as_deref() {
        Some("--help" | "-h") => {
            println!("szu-net-tray  Linux 桌面版（egui / CPU）\n--tray  启动到托盘，无托盘时打开窗口\n关闭窗口（Mod+Q）收进托盘，无托盘时退出；Ctrl+Q 退出程序\n开机自启动和加入应用菜单：账号设置\n配置：$XDG_CONFIG_HOME/szu-net/config.ini，默认 ~/.config/szu-net/config.ini");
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
