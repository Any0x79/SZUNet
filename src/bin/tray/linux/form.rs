use super::*;
use szu_net::config::editor::{Fields, IPAD};
const DEVICES: [(&str, &str); 4] = [
    ("iPad", IPAD),
    ("电脑", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"),
    ("安卓", "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"),
    ("程序默认", ""),
];

#[derive(Clone, Copy)]
pub struct Palette {
    pub paper: Color32,
    pub card: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warning: Color32,
    pub error: Color32,
}

pub const HEADER: Color32 = Color32::from_rgb(21, 38, 60);
pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            paper: Color32::from_rgb(13, 21, 32),
            card: Color32::from_rgb(27, 40, 56),
            ink: Color32::from_rgb(230, 239, 246),
            muted: Color32::from_rgb(166, 187, 205),
            accent: Color32::from_rgb(95, 219, 195),
            on_accent: Color32::from_rgb(7, 38, 39),
            warning: Color32::from_rgb(255, 192, 102),
            error: Color32::from_rgb(255, 143, 151),
        }
    } else {
        Palette {
            paper: Color32::from_rgb(240, 245, 247),
            card: Color32::WHITE,
            ink: HEADER,
            muted: Color32::from_rgb(81, 101, 119),
            accent: Color32::from_rgb(0, 113, 101),
            on_accent: Color32::WHITE,
            warning: Color32::from_rgb(168, 83, 4),
            error: Color32::from_rgb(182, 45, 58),
        }
    }
}

pub fn card(ui: &Ui) -> Frame {
    Frame::new()
        .fill(palette(ui.visuals().dark_mode).card)
        .corner_radius(16)
        .inner_margin(20)
}
pub enum ActionStyle {
    Primary,
    Secondary,
    Selected,
    Minimize,
    Exit,
}

pub fn action(ui: &mut Ui, label: &str, width: f32, primary: bool) -> bool {
    styled_action(
        ui,
        label,
        width,
        if primary {
            ActionStyle::Primary
        } else {
            ActionStyle::Secondary
        },
    )
}

pub fn styled_action(ui: &mut Ui, label: &str, width: f32, style: ActionStyle) -> bool {
    let c = palette(ui.visuals().dark_mode);
    let outline = |color: Color32| Stroke::new(1.0_f32, color);
    let (bg, fg, stroke) = match style {
        ActionStyle::Primary => (c.accent, c.on_accent, Stroke::NONE),
        ActionStyle::Secondary => (c.paper, c.ink, outline(c.muted.gamma_multiply(0.42))),
        ActionStyle::Selected | ActionStyle::Minimize => (
            c.paper.lerp_to_gamma(c.accent, 0.13),
            c.accent,
            outline(c.accent.gamma_multiply(0.85)),
        ),
        ActionStyle::Exit => (c.card, c.ink, outline(c.muted.gamma_multiply(0.68))),
    };
    let minimize = matches!(style, ActionStyle::Minimize);
    // Measure the icon and label as a single centered group.
    let mut job = text::LayoutJob::default();
    job.append(
        label,
        if minimize { 22. } else { 0. },
        TextFormat::simple(FontId::proportional(15.), fg),
    );
    let galley = ui.painter().layout_job(job);
    let text_width = galley.size().x;
    let button = Button::new(galley).fill(bg).stroke(stroke).corner_radius(9);
    let response = ui.add_sized([width, 38.], button);
    if minimize {
        let center = response.rect.center() - vec2(text_width * 0.5 - 7., 0.);
        let line = Stroke::new(1.6_f32, fg);
        let painter = ui.painter();
        painter.line_segment([center - vec2(0., 7.), center + vec2(0., 2.)], line);
        painter.add(Shape::line(
            vec![
                center - vec2(4., 2.),
                center + vec2(0., 2.),
                center + vec2(4., -2.),
            ],
            line,
        ));
        painter.add(Shape::line(
            vec![
                center + vec2(-7., 3.),
                center + vec2(-7., 7.),
                center + vec2(7., 7.),
                center + vec2(7., 3.),
            ],
            line,
        ));
    }
    // A quick press should finish the hover fade immediately.
    let down = response.is_pointer_button_down_on();
    let hover = ui.ctx().animate_bool_with_time(
        response.id.with("hover"),
        down || response.hovered(),
        if down { 0.0 } else { 0.05 },
    );
    let press = if down { 1.0 } else { 0.0 };
    if hover + press > 0. {
        ui.painter().rect_filled(
            response.rect,
            9,
            fg.gamma_multiply(0.06 * hover + 0.08 * press),
        );
        ui.painter().rect_stroke(
            response.rect,
            9,
            Stroke::new(1.5_f32, fg.gamma_multiply(0.5 * hover)),
            StrokeKind::Inside,
        );
    }
    response.clicked()
}
fn input(ui: &mut Ui, name: &str, value: &mut String, secret: bool, hint: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [92., 30.],
            Label::new(RichText::new(name).color(palette(ui.visuals().dark_mode).muted)),
        );
        ui.add_sized(
            [ui.available_width(), 32.],
            TextEdit::singleline(value)
                .password(secret)
                .hint_text(hint)
                .margin(vec2(9., 7.)),
        );
    });
}
pub struct Form {
    pub fields: Fields,
    device: usize,
    advanced: bool,
}
impl Form {
    pub fn new(d: &Document) -> Self {
        let f = &d.fields;
        let fields = Fields {
            mode: f.mode,
            interval: f.interval.clone(),
            ua: f.ua.clone(),
            split: f.split,
            names: f.names.clone(),
            adapters: f.adapters.clone(),
            passwords: Default::default(),
        };
        Self {
            fields,
            device: DEVICES.iter().position(|(_, ua)| *ua == f.ua).unwrap_or(4),
            advanced: false,
        }
    }
    pub fn show(&mut self, ui: &mut Ui, d: &Document) {
        let f = &mut self.fields;
        card(ui).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("登录区域").strong().size(17.));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3.;
                for (i, label) in ["自动选择", "宿舍区", "教学区"].iter().enumerate() {
                    if styled_action(
                        ui,
                        label,
                        width,
                        if f.mode == i {
                            ActionStyle::Selected
                        } else {
                            ActionStyle::Secondary
                        },
                    ) {
                        f.mode = i;
                    }
                }
            });
            ui.checkbox(&mut f.split, "为两个区域分别设置账号");
            if d.fields.split && !f.split {
                ui.colored_label(
                    palette(ui.visuals().dark_mode).accent,
                    "保存后两区将共用下方账号与密码。",
                );
            }
            for i in 0..if f.split { 2 } else { 1 } {
                ui.push_id(i, |ui| {
                    if f.split {
                        ui.strong(["宿舍区", "教学区"][i]);
                    }
                    input(ui, "账号", &mut f.names[i], false, "校园卡账号");
                    input(
                        ui,
                        "密码",
                        &mut f.passwords[i],
                        true,
                        if d.saved[i] {
                            "已保存，留空不修改"
                        } else {
                            "请输入密码"
                        },
                    );
                });
            }
            ui.separator();
            input(ui, "间隔（秒）", &mut f.interval, false, "5 – 86400");
            let caption = if self.advanced {
                "收起高级设置"
            } else {
                "展开高级设置"
            };
            ui.toggle_value(&mut self.advanced, caption);
            if self.advanced {
                input(ui, "宿舍区网卡", &mut f.adapters[0], false, "auto");
                input(ui, "教学区网卡", &mut f.adapters[1], false, "auto");
                let before = self.device;
                ui.horizontal(|ui| {
                    ui.label("设备类型");
                    ComboBox::from_id_salt("device")
                        .selected_text(DEVICES.get(self.device).map_or("自定义", |x| x.0))
                        .show_ui(ui, |ui| {
                            for (i, (name, _)) in DEVICES.iter().enumerate() {
                                ui.selectable_value(&mut self.device, i, *name);
                            }
                            ui.selectable_value(&mut self.device, 4, "自定义");
                        });
                });
                if self.device != before {
                    f.ua = DEVICES.get(self.device).map_or("", |x| x.1).into();
                }
                if self.device == 4 {
                    input(ui, "自定义 UA", &mut f.ua, false, "User-Agent");
                }
            }
        });
        ui.label(
            RichText::new("密码明文存于本机配置。宿舍区使用 HTTP，请仅在可信校园网使用。")
                .size(13.)
                .color(palette(ui.visuals().dark_mode).muted),
        );
    }
    pub fn save(
        &mut self,
        doc: &Document,
        path: &std::path::Path,
    ) -> Result<Document, &'static str> {
        let f = &mut self.fields;
        if self.device == 4 && f.ua.trim().is_empty() {
            return Err("请填写自定义 UA");
        }
        for a in &mut f.adapters {
            *a = if a.trim().is_empty() {
                "auto".into()
            } else {
                a.trim().into()
            };
        }
        for i in 0..if f.split { 2 } else { 1 } {
            if f.names[i] != doc.fields.names[i] && f.passwords[i].is_empty() && doc.saved[i] {
                return Err("更换账号时请重新输入密码");
            }
        }
        doc.save(path, f, 0)?;
        Document::open(path)
    }
}

#[test]
fn saved_secret_stays_out_of_the_form() {
    let dir = std::env::temp_dir().join(format!("szu-form-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("config.ini");
    let doc = Document::open(&path).unwrap();
    let mut form = Form::new(&doc);
    form.fields.names[0] = "test".into();
    form.fields.passwords[0].push_str("example-only");
    let doc = form.save(&doc, &path).unwrap();
    let mut form = Form::new(&doc);
    assert!(form.fields.passwords.iter().all(|p| p.is_empty()));
    form.fields.interval = "30".into();
    let doc = form.save(&doc, &path).unwrap();
    assert!(config::load(&path, None, None)
        .unwrap()
        .iter()
        .all(|c| c.pass.as_str() == "example-only" && c.interval == 30));
    form.fields.names[0] = "different".into();
    assert!(form.save(&doc, &path).is_err());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
