//! Independent per-user XDG autostart and application menu entries.
use std::{
    env, fs,
    io::{ErrorKind, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

const HEADER: &str =
    "[Desktop Entry]\nType=Application\nName=SZU Net\nX-SZU-Net-Managed=true\nTerminal=false\n";
const MENU: &str = "Name[zh_CN]=深圳大学校园网\nIcon=network-workgroup\nCategories=Network;\n";
const CONFLICT: &str = "已有其他启动项，请检查目录。";

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Startup,
    Menu,
}

fn data_home(data: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    data.filter(|p| p.is_absolute()).or_else(|| {
        home.filter(|p| p.is_absolute())
            .map(|p| p.join(".local/share"))
    })
}

type Result<T> = std::result::Result<T, &'static str>;

fn entry(kind: Kind, exe: &Path) -> Result<String> {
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
    Ok(match kind {
        Kind::Startup => format!("{HEADER}Exec=\"{arg}\" --tray\n"),
        Kind::Menu => format!("{HEADER}{MENU}Exec=\"{arg}\"\n"),
    })
}

// Only accept the exact unmarked entry produced by linux/install-desktop.sh.
fn legacy_menu(data: &str, home: &Path) -> bool {
    let Some(home) = home.to_str().filter(|_| home.is_absolute()) else {
        return false;
    };
    data == format!("[Desktop Entry]\nType=Application\nName=SZU Net\nName[zh_CN]=深圳大学校园网\nExec=\"{home}/.local/bin/szu-net-tray\"\nIcon=network-workgroup\nTerminal=false\nCategories=Network;\n")
}

// Stage beside the destination so a running tray can be updated by rename.
fn install_tray(source: &Path, target: &Path) -> std::io::Result<()> {
    let bin = target.parent().unwrap();
    fs::create_dir_all(bin)?;
    match fs::symlink_metadata(target) {
        Ok(m) if !m.is_file() => return Err(ErrorKind::AlreadyExists.into()),
        Ok(_) if source == target => return Ok(()),
        Ok(_) => (),
        Err(e) if e.kind() == ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let temp = bin.join(format!(".szu-net-tray-{}", std::process::id()));
    let mut input = fs::File::open(source)?;
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = (|| {
        std::io::copy(&mut input, &mut output)?;
        output.set_permissions(fs::Permissions::from_mode(0o755))?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub struct Shortcut {
    install_path: Option<PathBuf>,
    path: PathBuf,
    kind: Kind,
    pub enabled: bool,
    pub notice: &'static str,
}

impl Shortcut {
    pub fn startup(config: &Path) -> Self {
        Self::startup_in(config, env::var_os("HOME").map(PathBuf::from))
    }
    fn startup_in(config: &Path, home: Option<PathBuf>) -> Self {
        let root = config.parent().unwrap().parent().unwrap();
        let target = home
            .filter(|p| p.is_absolute())
            .map(|p| p.join(".local/bin/szu-net-tray"));
        Self::new(
            root.join("autostart/szu-net.desktop"),
            Kind::Startup,
            target,
        )
    }
    pub fn is_startup(&self) -> bool {
        self.kind == Kind::Startup
    }
    fn target(&self) -> Result<PathBuf> {
        if self.is_startup() {
            self.install_path.clone().ok_or("无法读取用户目录")
        } else {
            env::current_exe().map_err(|_| "无法读取程序路径")
        }
    }
    pub fn menu() -> Option<Self> {
        let data = data_home(
            env::var_os("XDG_DATA_HOME").map(PathBuf::from),
            env::var_os("HOME").map(PathBuf::from),
        )?;
        Some(Self::new(
            data.join("applications/szu-net.desktop"),
            Kind::Menu,
            None,
        ))
    }
    fn new(path: PathBuf, kind: Kind, install_path: Option<PathBuf>) -> Self {
        let mut this = Self {
            path,
            kind,
            install_path,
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
        let managed = data
            .strip_prefix(HEADER)
            .is_some_and(|rest| match self.kind {
                Kind::Startup => rest.starts_with("Exec="),
                Kind::Menu => rest.starts_with(MENU),
            });
        let legacy = self.kind == Kind::Menu
            && env::var_os("HOME").is_some_and(|home| legacy_menu(&data, Path::new(&home)));
        if !managed && !legacy {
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
                let expected = self.target().ok().and_then(|p| entry(self.kind, &p).ok());
                // Older installer entries order metadata differently; only Exec determines the target.
                if expected.is_some_and(|entry| {
                    entry.lines().find(|line| line.starts_with("Exec="))
                        == data.lines().find(|line| line.starts_with("Exec="))
                }) {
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
                fs::remove_file(&self.path).map_err(|_| "无法关闭启动项")?;
            }
            return Ok(());
        }
        if current.is_some() {
            return Err(CONFLICT);
        }
        let data = entry(self.kind, exe)?;
        fs::create_dir_all(self.path.parent().unwrap()).map_err(|_| "无法创建目录")?;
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
        let result = self.target().and_then(|exe| {
            if self.is_startup() && !self.enabled {
                if self.read()?.is_some() {
                    return Err(CONFLICT);
                }
                entry(self.kind, &exe)?;
                let source = env::current_exe().map_err(|_| "无法读取程序路径")?;
                install_tray(&source, &exe).map_err(|_| "无法复制到 ~/.local/bin/")?;
            }
            self.set(!self.enabled, &exe)
        });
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
    let mut s = Shortcut::startup_in(&config, Some(dir.clone()));
    assert!(!s.enabled);
    s.toggle();
    assert!(s.enabled);
    assert_eq!(s.notice, "");
    assert!(Shortcut::startup_in(&config, Some(dir.clone())).enabled);
    let installed = dir.join(".local/bin/szu-net-tray");
    assert!(installed.is_file());
    assert_eq!(
        s.read().unwrap().unwrap(),
        entry(Kind::Startup, &installed).unwrap()
    );
    s.toggle();
    assert!(!s.path.exists());
    assert!(installed.is_file());
    fs::remove_dir_all(dir.join(".local")).unwrap();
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

#[test]
fn independent_menu_and_startup() {
    use std::os::unix::fs::symlink;
    let dir = env::temp_dir().join(format!("szu-menu-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let data = dir.join("data");
    assert_eq!(data_home(Some(data.clone()), None), Some(data.clone()));
    assert_eq!(
        data_home(Some("relative".into()), Some(dir.clone())),
        Some(dir.join(".local/share"))
    );
    assert_eq!(data_home(None, None), None);
    let path = data.join("applications/szu-net.desktop");
    let mut menu = Shortcut::new(path.clone(), Kind::Menu, None);
    let mut startup = Shortcut::startup_in(&dir.join("szu-net/config.ini"), Some(dir.clone()));
    assert!(!menu.enabled && !path.exists());
    startup.toggle();
    let original = fs::read(&startup.path).unwrap();
    menu.toggle();
    assert!(menu.enabled && menu.notice.is_empty());
    assert!(Shortcut::new(path.clone(), Kind::Menu, None).enabled);
    let data = fs::read_to_string(&path).unwrap();
    assert!(data.contains("Name[zh_CN]=深圳大学校园网"));
    assert!(data.contains("Categories=Network;"));
    assert!(!data.contains("--tray"));
    assert!(entry(Kind::Menu, Path::new("/opt/SZU Net/10%/tray"))
        .unwrap()
        .ends_with("Exec=\"/opt/SZU Net/10%%/tray\"\n"));
    if let Ok(status) = std::process::Command::new("desktop-file-validate")
        .arg(&path)
        .status()
    {
        assert!(status.success());
    }
    menu.toggle();
    assert!(!menu.enabled && !path.exists());
    assert_eq!(fs::read(&startup.path).unwrap(), original);
    fs::write(&path, "[Desktop Entry]\nName=Personal\n").unwrap();
    menu.toggle();
    assert!(!menu.enabled && !menu.notice.is_empty());
    assert!(menu.set(false, Path::new("/test")).is_err());
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "[Desktop Entry]\nName=Personal\n"
    );
    fs::remove_file(&path).unwrap();
    symlink(&startup.path, &path).unwrap();
    menu.toggle();
    assert!(!menu.enabled && !menu.notice.is_empty());
    assert_eq!(fs::read(&startup.path).unwrap(), original);
    startup.toggle();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_exact_legacy_installer_entry_is_recognized() {
    let old = "[Desktop Entry]\nType=Application\nName=SZU Net\nName[zh_CN]=深圳大学校园网\nExec=\"/home/test/.local/bin/szu-net-tray\"\nIcon=network-workgroup\nTerminal=false\nCategories=Network;\n";
    let home = Path::new("/home/test");
    assert!(legacy_menu(old, home));
    assert!(!legacy_menu(old, Path::new("/home/other")));
    assert!(!legacy_menu(&format!("{old}Hidden=true\n"), home));
}
