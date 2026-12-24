//! Linux per-user storage. Never embed the checkout's possibly edited config.ini.
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
type R<T> = Result<T, &'static str>;

pub const TEMPLATE: &str = "\
# Linux：明文密码，请保留 600 权限，只在可信校园网络使用。
[general]
profile=auto
interval_seconds=180
user_agent=Mozilla/5.0 (iPad; CPU OS 17_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.5 Mobile/15E148 Safari/604.1

[dorm]
username=
password=
interface=auto
# 仅限校内。HTTP 明文传输密码。
portal_url=http://172.30.255.42:801/eportal/portal/login/

[teaching]
username=
password=
interface=auto
ac_id=1
";

pub fn config_path() -> R<PathBuf> {
    let absolute = |k| {
        env::var_os(k)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    let dir = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|p| p.join(".config")))
        .ok_or("找不到用户配置目录，请指定 --config")?;
    Ok(dir.join("szu-net/config.ini"))
}

fn prepare(path: &Path) -> R<()> {
    let parent = path.parent().ok_or("配置路径无效")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)
        .map_err(|_| "无法创建用户配置目录")
}

pub fn init(path: &Path) -> R<()> {
    write_checked(path, None, TEMPLATE)
}

// Hold the sidecar across atomic INI replacements. A desktop and a service
// using the same config must not submit simultaneous login requests.
pub fn monitor_lock(path: &Path) -> R<File> {
    prepare(path)?;
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(lock)
        .map_err(|_| "无法在配置目录创建监控锁")?;
    f.try_lock()
        .map_err(|_| "此配置已由另一个实例监控，请先退出桌面版或停止后台服务。")?;
    Ok(f)
}

pub(crate) fn write_checked(path: &Path, expected: Option<&str>, output: &str) -> R<()> {
    if output.len() > 65536 {
        return Err("INI 超过 64 KiB");
    }
    prepare(path)?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| "无法创建私有临时配置")?;
    let result = (|| -> io::Result<()> {
        f.write_all(output.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Some(before) = expected {
            let meta = path.symlink_metadata()?;
            if !meta.is_file()
                || meta.permissions().readonly()
                || meta.len() != before.len() as u64
                || zeroize::Zeroizing::new(fs::read_to_string(path)?).as_str() != before
            {
                return Err(io::Error::other("changed"));
            }
            fs::rename(&tmp, path)
        } else {
            // Publish only a complete file, without clobbering existing data.
            fs::hard_link(&tmp, path)
        }
    })();
    if expected.is_none() || result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(|e| {
        if e.kind() == io::ErrorKind::AlreadyExists {
            "配置已存在，未覆盖原文件"
        } else {
            "无法安全保存，请检查配置文件、权限和目录"
        }
    })
}

#[test]
fn private_and_exclusive() {
    use std::os::unix::fs::PermissionsExt;
    let dir = env::temp_dir().join(format!("szu-linux-{}", std::process::id()));
    let path = dir.join("config.ini");
    init(&path).unwrap();
    assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert!(init(&path).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), TEMPLATE);
    let guard = monitor_lock(&path).unwrap();
    assert!(monitor_lock(&path).is_err());
    drop(guard);
    assert!(monitor_lock(&path).is_ok());
    fs::remove_file(path).unwrap();
    fs::remove_file(dir.join("config.ini.lock")).unwrap();
    fs::remove_dir(dir).unwrap();
}
