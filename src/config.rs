use std::{collections::HashMap, fs, io::Read, net::Ipv4Addr, path::Path};
use url::Url;
use zeroize::Zeroizing;
type R<T> = Result<T, &'static str>;
pub struct Config {
    pub kind: &'static str,
    pub user: String,
    pub pass: Zeroizing<String>,
    pub interface: String,
    pub ac: String,
    pub portal: Url,
    pub probe: Url,
    pub status: u16,
    pub body: String,
    pub ua: String,
    pub interval: u64,
    pub(crate) debug_log: Option<std::path::PathBuf>,
}
#[cfg(windows)]
fn protect(input: &[u8], encrypt: bool) -> R<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut _,
    };
    // Both calls allocate the output with LocalAlloc. Never use machine scope.
    unsafe {
        let mut dst = std::mem::zeroed();
        let ok = if encrypt {
            CryptProtectData(
                &src,
                null(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        } else {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null_mut(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut dst,
            )
        };
        if ok == 0 {
            return Err("DPAPI 失败，请确认 Windows 账户或重新填入密码");
        }
        let buf = std::slice::from_raw_parts_mut(dst.pbData, dst.cbData as usize);
        let result = buf.to_vec();
        zeroize::Zeroize::zeroize(buf);
        LocalFree(dst.pbData.cast());
        Ok(result)
    }
}
fn secret(value: &str) -> R<Zeroizing<String>> {
    if let Some(_raw) = value.strip_prefix("dpapi:") {
        #[cfg(windows)]
        {
            let bytes = hex::decode(_raw).map_err(|_| "DPAPI 密文格式错误")?;
            return String::from_utf8(protect(&bytes, false)?)
                .map(Zeroizing::new)
                .map_err(|_| "密码编码错误");
        }
        #[cfg(not(windows))]
        return Err("无法读取 Windows DPAPI 密码，请在 Linux 上重新填写");
    }
    Ok(Zeroizing::new(value.to_owned()))
}
#[cfg(windows)]
fn migrate(path: &Path, text: &str) -> R<()> {
    let mut output = String::new();
    for line in text.split_inclusive('\n') {
        if let Some((left, right)) = line.split_once('=') {
            let value = right.trim();
            if left.trim() == "password" && !value.is_empty() && !value.starts_with("dpapi:") {
                if value.len() > 1024 {
                    return Err("密码过长");
                }
                let enc = protect(value.as_bytes(), true)?;
                output.push_str(left);
                output.push_str("=dpapi:");
                output.push_str(&hex::encode(enc));
                output.push_str(&right[right.trim_end().len()..]);
                continue;
            }
        }
        output.push_str(line);
    }
    write_checked(path, Some(text), &output)
}
#[cfg(windows)]
fn write_checked(path: &Path, text: Option<&str>, output: &str) -> R<()> {
    use std::io::Write;
    if Some(output) == text {
        return Ok(());
    }
    if output.len() > 65536 {
        return Err("加密后 INI 超过 64 KiB");
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let mut f = fs::File::create_new(&tmp).map_err(|_| "无法写入配置目录")?;
    let result = (|| -> std::io::Result<()> {
        f.write_all(output.as_bytes())?;
        f.sync_all()?;
        drop(f);
        let Some(text) = text else {
            // First save: never overwrite a file created by a different editor.
            use std::os::windows::ffi::OsStrExt;
            use windows_sys::Win32::Storage::FileSystem::MoveFileW;
            let wide = |p: &Path| {
                p.as_os_str()
                    .encode_wide()
                    .chain(Some(0))
                    .collect::<Vec<u16>>()
            };
            if unsafe { MoveFileW(wide(&tmp).as_ptr(), wide(path).as_ptr()) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            return Ok(());
        };
        if Zeroizing::new(fs::read_to_string(path)?).as_str() != text {
            return Err(std::io::Error::other("changed"));
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
        return Err("无法安全更新 INI，请检查权限后重试");
    }
    Ok(())
}
fn url(s: &str) -> R<Url> {
    let u = Url::parse(s).map_err(|_| "URL 无效")?;
    if !matches!(u.scheme(), "http" | "https")
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || s.contains('\\')
    {
        return Err("URL 无效");
    }
    Ok(u)
}
pub fn load(path: &Path, profile: Option<&str>, interval: Option<u64>) -> R<Vec<Config>> {
    let text = read_text(path)?;
    let mut configs = parse(&text, profile, interval)?;
    for c in &mut configs {
        if let Some(log) = &mut c.debug_log {
            *log = path.with_file_name("SZU-Net.log");
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("SZU-Net.log"))
            {
                return Err("配置文件与日志同名");
            }
        }
    }
    #[cfg(windows)]
    migrate(path, &text)?;
    Ok(configs)
}

#[cfg(any(windows, target_os = "linux"))]
pub mod editor;

#[cfg(target_os = "linux")]
use crate::linux::write_checked;

fn read_text(path: &Path) -> R<Zeroizing<String>> {
    let mut text = Zeroizing::new(String::new());
    fs::File::open(path)
        .and_then(|f| f.take(65537).read_to_string(&mut text))
        .map_err(|_| "无法读取 UTF-8 config.ini")?;
    if text.len() > 65536 || text.contains('\0') {
        return Err("INI 过大或包含空字符");
    }
    Ok(text)
}
fn entries(text: &str) -> R<HashMap<(&str, &str), &str>> {
    let mut map = HashMap::new();
    let mut group = "";
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(g) = line.strip_prefix('[').and_then(|v| v.strip_suffix(']')) {
            group = g.trim();
            if !matches!(group, "general" | "teaching" | "dorm" | "probe") {
                return Err("未知 INI 分组");
            }
            continue;
        }
        let (k, v) = line.split_once('=').ok_or("INI 格式无效")?;
        let k = k.trim();
        // Legacy gateway_ipv4 and allow_insecure_http keys are accepted but ignored.
        if !matches!(
            (group, k),
            (
                "general",
                "profile" | "user_agent" | "interval_seconds" | "shared_credentials" | "debug_log"
            ) | (
                "dorm" | "teaching",
                "username" | "password" | "interface" | "gateway_ipv4"
            ) | ("dorm", "portal_url" | "allow_insecure_http")
                | ("teaching", "ac_id")
                | ("probe", "url" | "expected_status" | "expected_body")
        ) || map.insert((group, k), v.trim()).is_some()
        {
            return Err("未知或重复配置项");
        }
    }
    Ok(map)
}
fn default_ua() -> String {
    #[cfg(windows)]
    {
        #[link(name = "urlmon")]
        extern "system" {
            fn ObtainUserAgentString(option: u32, buf: *mut u8, size: *mut u32) -> i32;
        }
        let mut buf = [0u8; 513];
        let mut size = buf.len() as u32;
        // URLMon writes a NUL-terminated ANSI string; only accept printable HTTP bytes.
        if unsafe { ObtainUserAgentString(0, buf.as_mut_ptr(), &mut size) } == 0 {
            if let Ok(ua) = std::ffi::CStr::from_bytes_until_nul(&buf) {
                let bytes = ua.to_bytes();
                if !bytes.is_empty() && bytes.iter().all(|b| (32..127).contains(b)) {
                    return ua.to_string_lossy().into_owned();
                }
            }
        }
    }
    format!(
        "SZU-Net/{} ({}; {})",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}

fn parse(text: &str, profile: Option<&str>, interval: Option<u64>) -> R<Vec<Config>> {
    let map = entries(text)?;
    let get = |g, k| map.get(&(g, k)).copied();
    let mode = profile.unwrap_or(get("general", "profile").unwrap_or("teaching"));
    let seconds = match interval {
        Some(i) => i,
        None => get("general", "interval_seconds")
            .unwrap_or("180")
            .parse()
            .map_err(|_| "检测间隔无效")?,
    };
    if !(5..=86400).contains(&seconds) {
        return Err("检测间隔应为 5–86400 秒");
    }
    let portal =
        url(get("dorm", "portal_url").unwrap_or("http://172.30.255.42:801/eportal/portal/login/"))?;
    if portal.query().is_some()
        || portal.path() == "/"
        || portal.scheme() == "http"
            && !portal
                .host_str()
                .and_then(|v| v.parse::<Ipv4Addr>().ok())
                .is_some_and(|v| v.is_private())
    {
        return Err("门户地址须为 HTTPS 或私网 IPv4 HTTP 路径");
    }
    let ua = match get("general", "user_agent").unwrap_or("") {
        "" => default_ua(),
        v => v.to_owned(),
    };
    if ua.len() > 512 || !ua.bytes().all(|x| (32..127).contains(&x)) {
        return Err("UA 无效");
    }
    let mut configs = vec![];
    for kind in ["teaching", "dorm"] {
        if mode != "auto" && mode != kind {
            continue;
        }
        let user = get(kind, "username").unwrap_or("");
        if user.is_empty() || user.len() > 253 || user.chars().any(char::is_control) {
            return Err("请填写 username");
        }
        let pass = secret(get(kind, "password").unwrap_or(""))?;
        if pass.len() > 1024 || pass.contains(['\0', '\r', '\n']) {
            return Err("密码无效");
        }
        let interface = get(kind, "interface")
            .filter(|v| !v.is_empty())
            .unwrap_or("auto")
            .to_owned();
        let status = get("probe", "expected_status")
            .unwrap_or("200")
            .parse()
            .ok()
            .filter(|v| (200..300).contains(v))
            .ok_or("检测状态码无效")?;
        let ac = get("teaching", "ac_id")
            .unwrap_or("1")
            .parse::<std::num::NonZeroU16>()
            .map_err(|_| "ac_id 无效")?
            .to_string();
        configs.push(Config {
            kind,
            user: user.into(),
            pass,
            interface,
            status,
            ac,
            portal: portal.clone(),
            ua: ua.clone(),
            interval: seconds,
            debug_log: match get("general", "debug_log").unwrap_or("false") {
                "true" => Some(Default::default()),
                "false" => None,
                _ => return Err("debug_log 应为 true 或 false"),
            },
            probe: url(
                get("probe", "url").unwrap_or("http://www.msftconnecttest.com/connecttest.txt")
            )?,
            body: get("probe", "expected_body")
                .unwrap_or("Microsoft Connect Test")
                .into(),
        });
    }
    if configs.is_empty() {
        return Err("profile 无效");
    }
    Ok(configs)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_round_trip() {
        let p = std::env::temp_dir().join(format!("szu-{}-test.ini", std::process::id()));
        let data="\u{feff}# 测试\r\n[general]\r\nprofile=dorm\r\nuser_agent=\r\n[dorm]\r\nusername=t\r\npassword = a=b#c\r\n";
        fs::write(&p, data).unwrap();
        for _ in 0..2 {
            let c = load(&p, None, None).unwrap();
            assert_eq!(c[0].pass.as_str(), "a=b#c");
            assert_eq!(c[0].ua, default_ua());
            assert!(!c[0].ua.is_empty());
            assert_eq!(c[0].interface, "auto");
        }
        #[cfg(windows)]
        assert!(fs::read_to_string(&p).unwrap().contains("password =dpapi:"));
        for bad in [
            "password=x",
            "portal_url=http://example.com/login",
            "portal_url=http://10.1.2.3/login?x",
            "unknown=1",
        ] {
            let s = format!("{data}{bad}");
            fs::write(&p, &s).unwrap();
            assert!(load(&p, None, None).is_err());
            assert_eq!(fs::read_to_string(&p).unwrap(), s);
        }
        fs::remove_file(p).unwrap();
    }
}
