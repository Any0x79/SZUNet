use gtk::{prelude::*, CheckButton, ComboBoxText, Entry, Grid, Label};
use szu_net::config::editor::{Document, Fields, IPAD};
use zeroize::Zeroizing;

const DEVICES: [(&str, &str); 4] = [
    ("iPad", IPAD),
    ("电脑", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"),
    ("安卓", "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"),
    ("程序默认", ""),
];

pub struct Form {
    pub grid: Grid,
    mode: ComboBoxText,
    device: ComboBoxText,
    interval: Entry,
    ua: Entry,
    names: [Entry; 2],
    passwords: [Entry; 2],
    adapters: [Entry; 2],
    split: CheckButton,
}

fn row(grid: &Grid, i: i32, title: &str, widget: &impl IsA<gtk::Widget>) -> Label {
    let label = Label::new(Some(title));
    label.set_xalign(0.);
    widget.set_hexpand(true);
    grid.attach(&label, 0, i, 1, 1);
    grid.attach(widget, 1, i, 1, 1);
    label
}
fn entry(value: &str) -> Entry {
    let v = Entry::new();
    v.set_text(value);
    v
}

impl Form {
    pub fn new(document: &Document) -> Self {
        let f = &document.fields;
        let grid = Grid::builder().row_spacing(8).column_spacing(16).build();
        let mode = ComboBoxText::new();
        for name in ["自动选择", "宿舍区", "教学区"] {
            mode.append_text(name);
        }
        mode.set_active(Some(f.mode as u32));
        row(&grid, 0, "登录模式", &mode);
        let names = f.names.each_ref().map(|v| entry(v));
        let passwords = document.saved.map(|saved| {
            let e = Entry::new();
            e.set_visibility(false);
            e.set_placeholder_text(Some(if saved {
                "已保存，留空不修改"
            } else {
                "请输入密码"
            }));
            e
        });
        let account = row(&grid, 1, "校园卡账号", &names[0]);
        row(&grid, 2, "密码", &passwords[0]);
        let split = CheckButton::with_label("教学区使用独立账号（取消后共用上方账号）");
        grid.attach(&split, 0, 3, 2, 1);
        let teacher = row(&grid, 4, "教学区账号", &names[1]);
        let password = row(&grid, 5, "教学区密码", &passwords[1]);
        let device = ComboBoxText::new();
        for (label, _) in DEVICES {
            device.append_text(label);
        }
        device.append_text("自定义 UA");
        row(&grid, 6, "设备类型", &device);
        let preset = DEVICES.iter().position(|(_, value)| *value == f.ua);
        let ua = entry(if preset.is_none() { &f.ua } else { "" });
        let custom = row(&grid, 7, "自定义 UA", &ua);
        let interval = entry(&f.interval);
        row(&grid, 8, "检测间隔（秒）", &interval);
        let adapters = f.adapters.each_ref().map(|v| entry(v));
        row(&grid, 9, "宿舍区网卡", &adapters[0]);
        row(&grid, 10, "教学区网卡", &adapters[1]);
        let note = Label::new(Some("网卡填 auto 或接口名。密码明文保存在私有配置中。\n宿舍区使用 HTTP，请仅在可信校园网启用。"));
        note.set_xalign(0.);
        note.style_context().add_class("dim-label");
        grid.attach(&note, 0, 11, 2, 1);
        grid.show_all();
        grid.set_no_show_all(true);
        grid.show();

        let extra = [
            teacher.upcast::<gtk::Widget>(),
            password.upcast(),
            names[1].clone().upcast(),
            passwords[1].clone().upcast(),
        ];
        let toggle = move |button: &CheckButton| {
            let separate = button.is_active();
            account.set_text(if separate {
                "宿舍区账号"
            } else {
                "校园卡账号"
            });
            for w in &extra {
                w.set_visible(separate);
            }
        };
        split.set_active(f.split);
        toggle(&split);
        split.connect_toggled(toggle);
        let field = ua.clone();
        device.connect_changed(move |d| {
            let visible = d.active() == Some(DEVICES.len() as u32);
            custom.set_visible(visible);
            field.set_visible(visible);
        });
        device.set_active(Some(preset.unwrap_or(DEVICES.len()) as u32));
        Self {
            grid,
            mode,
            device,
            interval,
            ua,
            names,
            passwords,
            adapters,
            split,
        }
    }

    pub fn fields(&self) -> Result<Fields, &'static str> {
        let ua = match DEVICES.get(self.device.active().ok_or("请选择设备类型")? as usize) {
            Some((_, value)) => value.to_string(),
            None => {
                let value = self.ua.text().trim().to_owned();
                if value.is_empty() {
                    return Err("请输入自定义 UA");
                }
                value
            }
        };
        Ok(Fields {
            mode: self.mode.active().ok_or("请选择登录模式")? as usize,
            interval: self.interval.text().trim().into(),
            ua,
            split: self.split.is_active(),
            names: self.names.each_ref().map(|e| e.text().to_string()),
            passwords: self
                .passwords
                .each_ref()
                .map(|e| Zeroizing::new(e.text().to_string())),
            adapters: self.adapters.each_ref().map(|e| {
                let name = e.text();
                if name.trim().is_empty() {
                    "auto".into()
                } else {
                    name.trim().to_owned()
                }
            }),
        })
    }

    pub fn cleared(&self, doc: &Document) {
        for (field, saved) in self.passwords.iter().zip(doc.saved) {
            field.set_text("");
            field.set_placeholder_text(Some(if saved {
                "已保存，留空不修改"
            } else {
                "请输入密码"
            }));
        }
    }
}
