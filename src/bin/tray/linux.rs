//! GTK is confined to the main thread. The monitor can be replaced only after
//! its old worker has stopped, including any scoped authentication request.
#[path = "linux/form.rs"]
mod form;
use gtk::{glib, prelude::*, Application, ApplicationWindow, Button, Label, Notebook, Orientation};
use ksni::blocking::TrayMethods;
use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{channel, Sender},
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
    Open(u32),
    Quit,
    TrayLost,
    Status(String, TrayState),
    Checked(String, TrayState),
    Apply,
}

struct Icon(Sender<Event>, TrayState);
fn frames(bytes: &[u8]) -> Vec<gtk::gdk_pixbuf::Pixbuf> {
    // Each embedded ICO entry contains a PNG at the requested physical size.
    bytes[6..]
        .chunks_exact(16)
        .take(bytes[4] as usize)
        .map(|e| {
            let size = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
            let start = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
            let loader = gtk::gdk_pixbuf::PixbufLoader::with_type("png").unwrap();
            loader.write(&bytes[start..start + size]).unwrap();
            loader.close().unwrap();
            loader.pixbuf().unwrap()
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
            let width = p.width();
            let height = p.height();
            let mut data = p.read_pixel_bytes().as_ref().to_vec();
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
        let _ = self.0.send(Event::Open(0));
    }
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        let _ = self.0.send(Event::TrayLost);
        false
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: "运行状态".into(),
                activate: Box::new(|s: &mut Self| {
                    let _ = s.0.send(Event::Open(0));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "编辑配置".into(),
                activate: Box::new(|s: &mut Self| {
                    let _ = s.0.send(Event::Open(1));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "退出".into(),
                activate: Box::new(|s: &mut Self| {
                    let _ = s.0.send(Event::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ]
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

fn panel() -> gtk::Box {
    let b = gtk::Box::new(Orientation::Vertical, 12);
    b.set_border_width(18);
    b
}

fn open(app: &Application, path: PathBuf) -> Result<(), &'static str> {
    let guard = linux::monitor_lock(&path)?;
    let document = Document::open(&path)?;
    let form = form::Form::new(&document);
    let document = std::cell::RefCell::new(document);
    let win = ApplicationWindow::builder()
        .application(app)
        .title("SZU Net")
        .default_width(460)
        .build();
    let brand = frames(include_bytes!("../../tray.ico"));
    win.set_icon_list(&brand);
    let tabs = Notebook::new();
    win.add(&tabs);
    let home = panel();
    let settings = panel();
    tabs.append_page(&home, Some(&Label::new(Some("运行状态"))));
    tabs.append_page(&settings, Some(&Label::new(Some("设置"))));
    let status = Label::new(Some("请先填写校园卡账号和密码"));
    status.set_line_wrap(true);
    let details = Label::new(None);
    details.set_selectable(true);
    let check = Button::with_label("立即检测");
    let quit = Button::with_label("退出程序");
    let note = Label::new(None);
    note.style_context().add_class("dim-label");
    home.pack_start(
        &gtk::Image::from_pixbuf(brand.iter().find(|p| p.width() == 64)),
        true,
        true,
        0,
    );
    home.add(&status);
    home.add(&details);
    home.add(&check);
    home.add(&quit);
    home.pack_end(&note, true, true, 0);
    let error = Label::new(None);
    error.set_line_wrap(true);
    let save = Button::with_label("保存并应用");
    save.style_context().add_class("suggested-action");
    settings.add(&form.grid);
    settings.add(&error);
    settings.add(&save);
    let (tx, rx) = channel();
    let icon = Icon(tx.clone(), TrayState::Offline).spawn().ok();
    let can_hide = Rc::new(Cell::new(icon.is_some()));
    let mut shown = TrayState::Offline;
    let mut refresh = move |state: TrayState| {
        if shown != state {
            if let Some(handle) = &icon {
                handle.update(move |i| i.1 = state);
            }
            shown = state;
        }
    };
    let hint = || "没有可用的系统托盘，关闭窗口将退出程序。";
    note.set_text(if can_hide.get() {
        "关闭窗口后在托盘继续监控。"
    } else {
        hint()
    });
    let hide = can_hide.clone();
    win.connect_delete_event(move |w, _| {
        if hide.get() {
            w.hide();
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    let sender = tx.clone();
    quit.connect_clicked(move |_| {
        let _ = sender.send(Event::Quit);
    });
    let sender = tx.clone();
    let p = path.clone();
    check.connect_clicked(move |btn| {
        btn.set_sensitive(false);
        let sender = sender.clone();
        let p = p.clone();
        thread::spawn(move || {
            let result = config::load(&p, None, None).and_then(|c| szu_net::check_access(&c));
            let state = TrayState::from_result(match &result {
                Ok((_, m)) => m,
                Err(e) => e,
            });
            let text = match result {
                Ok((n, m)) => format!(
                    "{}\n{}   ·   {}   ·   网关 {}",
                    status_zh(m),
                    n.id,
                    n.ip,
                    n.gateway
                ),
                Err(message) if szu_net::no_network(message) => status_zh(message).into(),
                Err(message) => message.into(),
            };
            let _ = sender.send(Event::Checked(text, state));
        });
    });
    let sender = tx.clone();
    let p = path.clone();
    let ready = config::load(&path, None, None).is_ok();
    save.connect_clicked(move |_| {
        let result = form.fields().and_then(|fields| {
            document.borrow().save(&p, &fields, 0)?;
            Document::open(&p)
        });
        match result {
            Ok(doc) => {
                form.cleared(&doc);
                document.replace(doc);
                error.set_text("");
                let _ = sender.send(Event::Apply);
            }
            Err(e) => error.set_text(e),
        }
    });
    win.show_all();
    check.set_sensitive(ready);
    if ready {
        let _ = tx.send(Event::Apply);
    } else {
        tabs.set_current_page(Some(1));
    }
    let mut worker: Option<Worker> = None;
    let mut restart = false;
    glib::timeout_add_local(Duration::from_millis(150), move || {
        let _keep = &guard;
        if win.application().is_none() {
            if let Some(w) = &worker {
                w.cancel();
            }
            return glib::ControlFlow::Break;
        }
        for event in rx.try_iter() {
            match event {
                Event::Open(i) => {
                    tabs.set_current_page(Some(i));
                    win.present();
                }
                Event::Quit => {
                    if let Some(w) = &worker {
                        w.cancel();
                    }
                    app_quit(&win);
                    return glib::ControlFlow::Break;
                }
                Event::TrayLost => {
                    can_hide.set(false);
                    note.set_text(hint());
                    win.present();
                }
                Event::Apply => {
                    refresh(TrayState::Offline);
                    tabs.set_current_page(Some(0));
                    status.set_text("正在应用设置…");
                    details.set_text("");
                    if let Some(w) = &worker {
                        w.cancel();
                    }
                    restart = true;
                }
                Event::Checked(text, state) => {
                    refresh(state);
                    check.set_sensitive(true);
                    details.set_text(&text);
                }
                Event::Status(text, state) if !restart => {
                    refresh(state);
                    if let Some((msg, net)) = text.split_once('\n') {
                        status.set_text(msg);
                        details.set_text(net);
                    } else {
                        status.set_text(&text);
                    }
                }
                _ => {}
            }
        }
        if restart && worker.as_ref().is_none_or(|w| w.task.is_finished()) {
            worker = Some(Worker::start(path.clone(), tx.clone()));
            restart = false;
            check.set_sensitive(true);
        }
        glib::ControlFlow::Continue
    });
    Ok(())
}

fn app_quit(win: &ApplicationWindow) {
    if let Some(app) = win.application() {
        app.quit();
    }
}

pub fn start() {
    if let Some(arg) = std::env::args().nth(1) {
        if arg == "--help" || arg == "-h" {
            println!("szu-net-tray  Linux 桌面版（GTK 3）\n配置：$XDG_CONFIG_HOME/szu-net/config.ini，默认 ~/.config/szu-net/config.ini");
            return;
        }
        eprintln!("请使用 szu-net-tray --help");
        std::process::exit(2);
    }
    let app = Application::builder()
        .application_id("cn.edu.szu.SzuNetClient")
        .build();
    app.connect_activate(|app| {
        if let Some(win) = app.active_window() {
            win.present();
            return;
        }
        if let Err(e) = linux::config_path().and_then(|path| open(app, path)) {
            let dialog = gtk::MessageDialog::builder()
                .text(e)
                .buttons(gtk::ButtonsType::Close)
                .message_type(gtk::MessageType::Error)
                .build();
            dialog.run();
            dialog.close();
        }
    });
    std::process::exit(app.run().value());
}
