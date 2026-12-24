//! Desktop editor: preserve unedited INI lines, including comments and opaque secrets.
use super::*;

pub const IPAD:&str="Mozilla/5.0 (iPad; CPU OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1";
pub const ZONES: [&str; 2] = ["dorm", "teaching"];
pub const MODES: [&str; 3] = ["auto", "dorm", "teaching"];
const CONFLICT: &str = "配置文件已在外部更改。请取消编辑，重新打开设置。";

pub struct Fields {
    pub mode: usize,
    pub interval: String,
    pub ua: String,
    pub split: bool,
    pub names: [String; 2],
    pub adapters: [String; 2],
    pub passwords: [Zeroizing<String>; 2],
}
pub struct Document {
    raw: Zeroizing<String>,
    fresh: bool,
    pub fields: Fields,
    pub saved: [bool; 2],
}
fn sealed(value: &str) -> R<String> {
    if value.len() > 1024 || value.contains(['\0', '\r', '\n']) {
        return Err("密码过长或含换行符");
    }
    #[cfg(windows)]
    return Ok(format!(
        "dpapi:{}",
        hex::encode(protect(value.as_bytes(), true)?)
    ));
    #[cfg(target_os = "linux")]
    if value.starts_with("dpapi:") || value.trim() != value {
        Err("Linux INI 不支持 dpapi: 前缀或首尾空格")
    } else {
        Ok(value.to_owned())
    }
}
impl Document {
    pub fn open(path: &Path) -> R<Self> {
        let fresh = !path.try_exists().map_err(|_| "无法访问配置文件")?;
        let raw = if fresh {
            #[cfg(windows)]
            let template = format!("# 运行设置\r\n[general]\r\nprofile=auto\r\ninterval_seconds=180\r\nuser_agent=\r\n\r\n[dorm]\r\ninterface=auto\r\n\r\n[teaching]\r\ninterface=auto\r\n");
            #[cfg(target_os = "linux")]
            let template = crate::linux::TEMPLATE.to_owned();
            Zeroizing::new(template)
        } else {
            read_text(path)?
        };
        let map = entries(&raw)?;
        let general = |key| map.get(&("general", key)).copied();
        let zone = |key| ZONES.map(|g| map.get(&(g, key)).copied().unwrap_or(""));
        let names = zone("username");
        let pass = zone("password");
        let saved = pass.map(|p| !p.is_empty() && secret(p).is_ok());
        let split = names[0] != names[1]
            || (pass[0] != pass[1]
                && !matches!((secret(pass[0]),secret(pass[1])),(Ok(a),Ok(b)) if a==b));
        let fields = Fields {
            mode: MODES
                .iter()
                .position(|v| *v == general("profile").unwrap_or("teaching"))
                .unwrap_or(0),
            interval: general("interval_seconds").unwrap_or("180").to_owned(),
            ua: general("user_agent").unwrap_or("").to_owned(),
            split,
            names: names.map(str::to_owned),
            adapters: zone("interface").map(|s| {
                if s.is_empty() {
                    "auto".into()
                } else {
                    s.into()
                }
            }),
            passwords: Default::default(),
        };
        Ok(Self {
            raw,
            fields,
            saved,
            fresh,
        })
    }
    pub fn changed(&self, path: &Path) -> bool {
        if self.fresh {
            return path.try_exists().unwrap_or(true);
        }
        read_text(path).map_or(true, |v| v != self.raw)
    }
    // For a deliberate merge, the caller identifies the source account.
    pub fn save(&self, path: &Path, new: &Fields, source: usize) -> R<bool> {
        if self.changed(path) {
            return Err(CONFLICT);
        }
        if source > 1 || new.mode >= MODES.len() {
            return Err("未选择登录模式或账号");
        }
        if !(5..=86400).contains(
            &new.interval
                .parse::<u64>()
                .map_err(|_| "检测间隔应为 5–86400 秒")?,
        ) {
            return Err("检测间隔应为 5–86400 秒");
        }
        let map = entries(&self.raw)?;
        let mut updates = Vec::new();
        let mut put = |g: &'static str, k: &'static str, v: &str, default: &str| {
            if map.get(&(g, k)).copied().unwrap_or(default) != v {
                updates.push((g, k, v.to_owned()));
            }
        };
        put("general", "profile", MODES[new.mode], "teaching");
        put("general", "user_agent", &new.ua, "");
        put("general", "interval_seconds", &new.interval, "180");
        let merge = self.fields.split && !new.split;
        for (i, g) in ZONES.into_iter().enumerate() {
            let j = if new.split { i } else { source };
            let name = new.names[j].trim();
            let required = new.mode == 0 || MODES[new.mode] == g;
            if required && name.is_empty() {
                return Err(if i == 0 {
                    "请填写宿舍区账号"
                } else {
                    "请填写教学区账号"
                });
            }
            if name.len() > 253 || name.chars().any(char::is_control) {
                return Err("账号过长或含无效字符");
            }
            put(g, "username", name, "");
            put(g, "interface", &new.adapters[i], "auto");
            let from = if merge { j } else { i };
            let old = map.get(&(ZONES[from], "password")).copied().unwrap_or("");
            if !new.passwords[j].is_empty() {
                put(g, "password", &sealed(&new.passwords[j])?, "");
            } else if required && !self.saved[from] {
                return Err(if i == 0 {
                    "请填写宿舍区密码"
                } else {
                    "请填写教学区密码"
                });
            } else if !old.is_empty() && !old.starts_with("dpapi:") {
                put(g, "password", &sealed(old)?, "");
            } else if merge {
                put(g, "password", old, "");
            }
        }
        if updates
            .iter()
            .any(|(_, _, v)| v.contains(['\0', '\n', '\r']))
        {
            return Err("配置项不能包含换行符");
        }
        let mut text = Zeroizing::new(self.raw.to_string());
        for (group, key, value) in updates {
            replace(&mut text, group, key, &value);
        }
        parse(&text, None, None)?;
        if *text == *self.raw {
            return Ok(false);
        }
        write_checked(path, (!self.fresh).then_some(self.raw.as_str()), &text)?;
        Ok(true)
    }
}
// Work with byte offsets into the original UTF-8, preserving BOM, CRLF and comments.
fn replace(text: &mut String, group: &str, key: &str, value: &str) {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut offset = text.len() - text.trim_start_matches('\u{feff}').len();
    let mut insert = None;
    for line in text[offset..].split_inclusive('\n') {
        let s = line.trim();
        if let Some(section) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if insert.is_some() {
                break;
            }
            if section.trim() == group {
                insert = Some(offset + line.len());
            }
        } else if insert.is_some() {
            if let Some((left, _)) = line.split_once('=') {
                if left.trim() == key {
                    let start = offset + left.len() + 1;
                    let end = offset + line.trim_end_matches(['\r', '\n']).len();
                    text.replace_range(start..end, value);
                    return;
                }
            }
        }
        offset += line.len();
    }
    let pos = insert.unwrap_or(text.len());
    let mut line = String::new();
    if pos != 0 && !text[..pos].ends_with('\n') {
        line.push_str(nl)
    }
    if insert.is_none() {
        line.push_str(&format!("[{group}]{nl}"))
    }
    line.push_str(&format!("{key}={value}{nl}"));
    text.insert_str(pos, &line);
}

#[test]
fn preserves_and_merges() {
    let p = std::env::temp_dir().join(format!("szu-edit-{}.ini", std::process::id()));
    let ini="\u{feff}# 原注释\r\n[general]\r\nprofile=auto\r\n[teaching]\r\nusername=t\r\npassword=first\r\nac_id=7\r\n[dorm]\r\nusername=d\r\npassword=second";
    fs::write(&p, ini).unwrap();
    load(&p, None, None).unwrap();
    let doc = Document::open(&p).unwrap();
    assert!(doc.fields.split);
    let mut f = Document::open(&p).unwrap().fields;
    f.interval = "4".into();
    assert!(doc.save(&p, &f, 0).is_err());
    assert!(!doc.changed(&p));
    f.interval = "5".into();
    doc.save(&p, &f, 0).unwrap();
    let edited = Document::open(&p).unwrap();
    assert_eq!(edited.raw.replace("interval_seconds=5\r\n", ""), *doc.raw);
    assert!(doc.save(&p, &f, 0).is_err());
    f.split = false;
    edited.save(&p, &f, 1).unwrap();
    let merged = Document::open(&p).unwrap();
    assert!(!merged.fields.split);
    f.names[0] = "new".into();
    let password = if cfg!(windows) {
        "dpapi:new#secret"
    } else {
        "new#secret"
    };
    f.passwords[0] = Zeroizing::new(password.into());
    merged.save(&p, &f, 0).unwrap();
    let updated = Document::open(&p).unwrap();
    assert!(!updated.fields.split);
    #[cfg(windows)]
    assert!(!updated.raw.contains("new#secret"));
    for c in load(&p, None, None).unwrap() {
        assert_eq!(c.pass.as_str(), password);
        assert_eq!(c.user, "new");
    }
    fs::remove_file(p).unwrap();
}

#[test]
fn first_save_is_private_and_conflict_safe() {
    let p = std::env::temp_dir().join(format!("szu-first-{}.ini", std::process::id()));
    let doc = Document::open(&p).unwrap();
    assert!(!p.exists());
    assert!(doc.fields.ua.is_empty());
    let mut f = Document::open(&p).unwrap().fields;
    f.names[0] = "test".into();
    f.passwords[0] = Zeroizing::new("dummy-credential".into());
    doc.save(&p, &f, 0).unwrap();
    let original = fs::read_to_string(&p).unwrap();
    #[cfg(windows)]
    {
        assert_eq!(original.matches("password=dpapi:").count(), 2);
        assert!(!original.contains("dummy-credential"));
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(p.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert_eq!(load(&p, None, None).unwrap().len(), 2);
    assert_eq!(doc.save(&p, &f, 0), Err(CONFLICT));
    let other = Document::open(&p).unwrap();
    let mut perm = p.metadata().unwrap().permissions();
    let rw = perm.clone();
    perm.set_readonly(true);
    fs::set_permissions(&p, perm).unwrap();
    f.interval = "100".into();
    let result = other.save(&p, &f, 0);
    fs::set_permissions(&p, rw).unwrap();
    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&p).unwrap(), original);
    fs::remove_file(p).unwrap();
}
