//! XDG desktop-session startup, independent of the optional systemd monitor.
use std::{
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const HEADER: &str =
    "[Desktop Entry]\nType=Application\nName=SZU Net\nX-SZU-Net-Managed=true\nTerminal=false\n";
const CONFLICT: &str = "已有其他启动项，请检查自启动目录。";
type Result<T> = std::result::Result<T, &'static str>;

fn entry(exe: &Path) -> Result<String> {
    let path = exe.to_str().ok_or("程序路径不是有效的 UTF-8")?;
    if !exe.is_absolute() || path.chars().any(char::is_control) {
        return Err("程序路径含无效字符");
    }
    // Exec quotes are parsed after Desktop Entry string unescaping.
    let mut arg = String::new();
    for c in path.chars() {
        match c {
            '%' => arg.push_str("%%"),
            '\\' => arg.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                arg.push_str(r"\\");
                arg.push(c);
            }
            _ => arg.push(c),
        }
    }
    Ok(format!("{HEADER}Exec=\"{arg}\" --tray\n"))
}

pub struct Startup {
    path: PathBuf,
    pub enabled: bool,
    pub notice: &'static str,
}

impl Startup {
    pub fn new(config: &Path) -> Self {
        // linux::config_path always returns <config root>/szu-net/config.ini.
        let root = config.parent().unwrap().parent().unwrap();
        let mut this = Self {
            path: root.join("autostart/szu-net.desktop"),
            enabled: false,
            notice: "",
        };
        this.refresh();
        this
    }
    fn read(&self) -> Result<Option<String>> {
        match fs::symlink_metadata(&self.path) {
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Ok(m) if m.is_file() && m.len() < 65536 => (),
            _ => return Err(CONFLICT),
        }
        let data = fs::read_to_string(&self.path).map_err(|_| CONFLICT)?;
        if !data.starts_with(HEADER) {
            return Err(CONFLICT);
        }
        Ok(Some(data))
    }
    pub fn refresh(&mut self) {
        self.enabled = false;
        self.notice = match self.read() {
            Ok(None) => "",
            Ok(Some(data)) => {
                self.enabled = true;
                if env::current_exe()
                    .ok()
                    .and_then(|p| entry(&p).ok())
                    .as_ref()
                    == Some(&data)
                {
                    ""
                } else {
                    "启动项指向其他路径，关闭再开启即可更新。"
                }
            }
            Err(e) => e,
        };
    }
    fn set(&self, enabled: bool, exe: &Path) -> Result<()> {
        let current = self.read()?;
        if !enabled {
            if current.is_some() {
                fs::remove_file(&self.path).map_err(|_| "无法关闭自启动")?;
            }
            return Ok(());
        }
        if current.is_some() {
            return Err(CONFLICT);
        }
        let data = entry(exe)?;
        fs::create_dir_all(self.path.parent().unwrap()).map_err(|_| "无法创建自启动目录")?;
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&self.path)
            .map_err(|_| "无法创建启动项")?;
        if file
            .write_all(data.as_bytes())
            .and_then(|_| file.sync_all())
            .is_err()
        {
            let _ = fs::remove_file(&self.path);
            return Err("无法写入启动项");
        }
        Ok(())
    }
    pub fn toggle(&mut self) {
        let result = env::current_exe()
            .map_err(|_| "无法读取程序路径")
            .and_then(|exe| self.set(!self.enabled, &exe));
        self.refresh();
        if let Err(e) = result {
            self.notice = e;
        }
    }
}

#[test]
fn toggle_private_startup() {
    use std::os::unix::fs::symlink;
    let dir = env::temp_dir().join(format!("szu-startup-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let config = dir.join("szu-net/config.ini");
    let mut s = Startup::new(&config);
    assert!(!s.enabled);
    s.toggle();
    assert!(s.enabled);
    assert_eq!(s.notice, "");
    assert!(Startup::new(&config).enabled);
    s.toggle();
    assert!(!s.path.exists());
    let exe = Path::new("/tmp/SZU Net/100%/szu-net-tray");
    s.set(true, exe).unwrap();
    assert!(s
        .read()
        .unwrap()
        .unwrap()
        .contains("Exec=\"/tmp/SZU Net/100%%/szu-net-tray\" --tray\n"));
    if let Ok(status) = std::process::Command::new("desktop-file-validate")
        .arg(&s.path)
        .status()
    {
        assert!(status.success());
    }
    s.set(false, exe).unwrap();
    fs::write(&s.path, "unmanaged").unwrap();
    assert!(s.set(false, exe).is_err());
    assert!(s.set(true, exe).is_err());
    assert_eq!(fs::read_to_string(&s.path).unwrap(), "unmanaged");
    fs::remove_file(&s.path).unwrap();
    symlink(&config, &s.path).unwrap();
    assert!(s.set(true, exe).is_err());
    assert!(!config.exists());
    fs::remove_file(&s.path).unwrap();
    fs::remove_dir(dir.join("autostart")).unwrap();
    fs::remove_dir(dir).unwrap();
}
