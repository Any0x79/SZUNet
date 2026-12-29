use super::config::Config;
use std::{
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: u64 = 1024 * 1024;
static WRITE: Mutex<()> = Mutex::new(());

impl Config {
    // Only fixed event names, status translations and numeric/enum metadata.
    // Never pass through request data, raw errors or response bodies.
    pub(crate) fn trace(&self, event: std::fmt::Arguments<'_>) {
        if let Some(path) = &self.debug_log {
            let _ = append(path, self.kind, event);
        }
    }
}

fn append(path: &Path, kind: &str, event: std::fmt::Arguments<'_>) -> io::Result<()> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let t = now.as_secs() % 86400;
    let line = format!(
        "{} {:02}:{:02}:{:02}.{:03} UTC [{kind}] {event}\n",
        now.as_secs(),
        t / 3600,
        t / 60 % 60,
        t % 60,
        now.subsec_millis()
    );
    let mut opts = OpenOptions::new();
    opts.create(true);
    #[cfg(windows)]
    opts.write(true);
    #[cfg(not(windows))]
    opts.append(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Ok(());
    }
    if meta.len() + line.len() as u64 > LIMIT {
        file.set_len(0)?;
    }
    #[cfg(windows)]
    {
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::End(0))?;
    }
    file.write_all(line.as_bytes())
}

#[test]
fn optional_bounded_log() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("szu-debug-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let ini = dir.join("config.ini");
    let log = dir.join("SZU-Net.log");
    for value in ["", "debug_log=false", "debug_log=true", "debug_log=invalid"] {
        fs::write(
            &ini,
            format!("[general]\nprofile=dorm\n{value}\n[dorm]\nusername=private_fixture\n"),
        )
        .unwrap();
        let profiles = super::config::load(&ini, None, None);
        if value.ends_with("invalid") {
            assert!(profiles.is_err());
            break;
        }
        let c = &profiles.unwrap()[0];
        c.trace(format_args!("start"));
        assert_eq!(log.exists(), value.ends_with("true"));
        if log.exists() {
            fs::write(&log, vec![0; LIMIT as usize]).unwrap();
            c.trace(format_args!("done"));
            let text = fs::read_to_string(&log).unwrap();
            assert!(text.ends_with("[dorm] done\n") && text.len() < 128);
            assert!(!text.contains("private_fixture"));
            fs::remove_file(&log).unwrap();
        }
    }
    fs::remove_file(ini).unwrap();
    fs::remove_dir(dir).unwrap();
}
