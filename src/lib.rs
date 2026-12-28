mod ac_id;
mod auth;
pub mod config;
mod http;
mod monitor;
pub use monitor::MonitorEvents;
#[cfg(target_os = "linux")]
pub mod linux;
pub mod network;
use auth::*;
use config::Config;
use http::*;
use network::Network;
use serde_json::Value;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use url::Url;
const ONLINE: &str = "Network is online.";
const ONLINE_BY_IP: &str = "Network is online (verified by local IP; portal username differs).";
const RECOVERED: &str = "Authentication succeeded and Internet access recovered.";
const ACCEPTED: &str = "Campus portal accepted the authentication request.";
const OFFLINE: &str = "Network is offline or requires authentication.";
const REJECT: &str = "Credentials rejected. Login paused until reload.";
const MISSING: &str = "Set password and reload.";
const STOP: &str = "Stopped.";
#[derive(PartialEq, Eq, Clone, Copy)]
pub enum Mode {
    Monitor,
    Once,
    Check,
}
pub enum Activity<'a> {
    Probe(&'a Network, &'static str),
    Authenticating,
    Finished(&'static str),
}
type Observer<'a> = dyn Fn(Activity<'_>) + Sync + 'a;
struct Session<'a> {
    events: Option<&'a MonitorEvents>,
    notify: &'a Observer<'a>,
    c: &'a Config,
    n: &'a Network,
    stop: &'a AtomicBool,
}
fn pause(stop: &AtomicBool, seconds: u64, events: Option<&MonitorEvents>) -> R<()> {
    if let Some(e) = events {
        return e
            .delay(Duration::from_secs(seconds))
            .then_some(())
            .ok_or(STOP);
    }
    for _ in 0..seconds * 5 {
        if stop.load(Ordering::Relaxed) {
            return Err(STOP);
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}
const TEACHING_HOST: &str = "net.szu.edu.cn";
fn teaching(path: &str) -> Url {
    Url::parse(&format!("https://{TEACHING_HOST}/cgi-bin/{path}")).unwrap()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Probe {
    Online,
    Dorm,
    Teaching,
    Offline,
}

fn redirect_hint(location: &str, dorm: &Url) -> Probe {
    // An HTTP redirect can rule out a dorm login, but never supply the
    // teaching endpoint or controller. Discover both over verified HTTPS.
    if Url::parse(location)
        .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.domain() == Some(TEACHING_HOST))
    {
        Probe::Teaching
    } else if same_portal(location, dorm) {
        Probe::Dorm
    } else {
        Probe::Offline
    }
}

fn same_portal(url: &str, portal: &Url) -> bool {
    Url::parse(url).is_ok_and(|u| {
        u.origin() == portal.origin()
            && (u.path() == portal.path() || u.path().starts_with("/eportal/"))
    })
}
fn success(v: &Value) -> bool {
    ["error", "res"]
        .iter()
        .any(|k| field(v, k).eq_ignore_ascii_case("ok"))
}
fn teaching_status(v: &Value, user: &str, ip: std::net::Ipv4Addr) -> R<Option<&'static str>> {
    if ["error", "res"]
        .iter()
        .any(|k| field(v, k).eq_ignore_ascii_case("not_online_error"))
    {
        return Ok(None);
    }
    if !success(v) {
        return Err(BAD);
    }
    let online = field(v, "user_name");
    if online.is_empty() || online == user {
        Ok(Some(ONLINE))
    } else if field(v, "online_ip").parse() == Ok(ip) {
        // The portal may return a canonical ID instead of the supplied login name.
        Ok(Some(ONLINE_BY_IP))
    } else {
        Err(BAD)
    }
}
impl Session<'_> {
    fn request(&self, url: Url, args: &[(&str, &str)]) -> R<Reply> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOP);
        }
        http::get(self.n, &self.c.ua, url, args)
    }
    fn json(&self, url: Url, args: &[(&str, &str)]) -> R<Value> {
        let r = self.request(url, args)?;
        if !(200..300).contains(&r.code) {
            return Err(DOWN);
        }
        let obj = object(&r.body, self.c.kind == "teaching").ok_or(BAD)?;
        if rejected(&obj) {
            return Err(REJECT);
        }
        Ok(obj)
    }
    fn status(&self) -> R<Option<&'static str>> {
        let v = self.json(teaching("rad_user_info"), &[("callback", "_")])?;
        teaching_status(&v, &self.c.user, self.n.ip)
    }
    fn probe(&self) -> R<Probe> {
        let result = self.probe_http();
        let message = match result {
            Ok(Probe::Online) => ONLINE,
            Ok(_) => OFFLINE,
            Err(e) => e,
        };
        (self.notify)(Activity::Probe(self.n, message));
        result
    }
    fn probe_http(&self) -> R<Probe> {
        let c = self.c;
        let r = match self.request(c.probe.clone(), &[]) {
            Err(DOWN) => return Ok(Probe::Offline),
            r => r?,
        };
        Ok(if r.code == c.status && r.body.trim() == c.body {
            Probe::Online
        } else if (300..400).contains(&r.code) {
            redirect_hint(&r.location, &c.portal)
        } else {
            Probe::Offline
        })
    }
    fn login(&self) -> R<&'static str> {
        let c = self.c;
        if c.pass.is_empty() {
            return Err(MISSING);
        }
        if c.kind == "dorm" {
            let v = self.json(
                c.portal.clone(),
                &[("user_account", &c.user), ("user_password", &c.pass)],
            )?;
            if one(&v["result"])
                || matches!(
                    field(&v, "msg").to_ascii_lowercase().as_str(),
                    "success" | "认证成功" | "登录成功" | "您已登录" | "already online"
                )
            {
                return Ok(ACCEPTED);
            }
        } else {
            let ac = ac_id::discover(&c.ac, |url| self.request(url, &[]))?;
            let data = self.json(
                teaching("get_challenge"),
                &[("callback", "_"), ("username", &c.user), ("ip", "")],
            )?;
            let token = field(&data, "challenge");
            let ip = field(&data, "client_ip");
            if !matches!(
                field(&data, "error").to_ascii_lowercase().as_str(),
                "" | "ok"
            ) || token.is_empty()
                || token.len() > 256
                || !token.bytes().all(|b| (33..=126).contains(&b))
                || !ip
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|v| !v.is_unspecified())
            {
                return Err(BAD);
            }
            let (pwd, info, sum) = srun(&c.user, &c.pass, token, ip, &ac);
            let os = if cfg!(windows) { "Windows" } else { "Linux" };
            let v = self.json(
                teaching("srun_portal"),
                &[
                    ("callback", "_"),
                    ("action", "login"),
                    ("username", &c.user),
                    ("password", &pwd),
                    ("os", os),
                    ("name", os),
                    ("double_stack", "0"),
                    ("info", &info),
                    ("chksum", &sum),
                    ("ac_id", &ac),
                    ("ip", ip),
                    ("n", "200"),
                    ("type", "1"),
                ],
            )?;
            if success(&v)
                || one(&v["st"])
                || field(&v, "error").eq_ignore_ascii_case("ip_already_online_error")
            {
                return Ok(ACCEPTED);
            }
        }
        Err(BAD)
    }
    fn cycle(&self, check: bool, paused: bool) -> R<&'static str> {
        self.checked_cycle(check, paused, None)
    }
    fn checked_cycle(&self, check: bool, paused: bool, initial: Option<Probe>) -> R<&'static str> {
        let c = self.c;
        if c.kind == "teaching" {
            if let Some(status) = self.status()? {
                return if self.probe()? == Probe::Online {
                    Ok(status)
                } else {
                    Err("Cannot verify Internet access. No login submitted.")
                };
            }
        } else {
            let probe = match initial {
                Some(v) => v,
                None => self.probe()?,
            };
            if probe == Probe::Online {
                return Ok(ONLINE);
            }
            if check || probe == Probe::Teaching {
                return Err(OFFLINE);
            }
            if paused {
                return Err(REJECT);
            }
            if probe == Probe::Offline {
                pause(self.stop, 2, self.events)?;
                match self.probe()? {
                    Probe::Online => return Ok(ONLINE),
                    Probe::Teaching => return Err(OFFLINE),
                    Probe::Dorm => {}
                    Probe::Offline => reachable(self.n, &c.portal)?,
                }
            }
        }
        if check {
            return Err(OFFLINE);
        }
        if paused {
            return Err(REJECT);
        }
        (self.notify)(Activity::Authenticating);
        self.login()?;
        for secs in [2, 4, 8] {
            pause(self.stop, secs, self.events)?;
            let result = if c.kind == "teaching" {
                match self.status()? {
                    None => continue,
                    Some(ONLINE_BY_IP) => ONLINE_BY_IP,
                    Some(_) => RECOVERED,
                }
            } else {
                RECOVERED
            };
            if self.probe()? == Probe::Online {
                return Ok(result);
            }
        }
        Err("Login accepted but Internet access has not recovered.")
    }
}
fn delay(msg: &str, normal: u64, backoff: &mut u64) -> u64 {
    if matches!(
        msg,
        ONLINE | ONLINE_BY_IP | RECOVERED | ACCEPTED | REJECT | MISSING | NO_NET
    ) {
        *backoff = 15;
        return if msg == NO_NET {
            normal.min(30)
        } else {
            normal
        };
    }
    let d = *backoff;
    *backoff = (2 * d).min(900);
    d
}
pub fn run(
    profiles: &[Config],
    mode: Mode,
    stop: &AtomicBool,
    report: impl Fn(&str, &str) + Sync,
) -> i32 {
    run_observed(profiles, mode, stop, report, &|_| {})
}
/// One connectivity probe only. No portal requests, writes or credential submissions.
pub fn check_access(profiles: &[Config]) -> R<(Network, &'static str)> {
    let (c, n) = profiles
        .iter()
        .rev()
        .find_map(|c| network::select(c).map(|n| (c, n)))
        .ok_or(NO_NET)?;
    let stop = AtomicBool::new(false);
    let msg = match (Session {
        events: None,
        c,
        n: &n,
        stop: &stop,
        notify: &|_| {},
    })
    .probe_http()
    {
        Ok(Probe::Online) => ONLINE,
        Ok(_) => OFFLINE,
        Err(e) => e,
    };
    Ok((n, msg))
}
pub fn run_observed(
    profiles: &[Config],
    mode: Mode,
    stop: &AtomicBool,
    report: impl Fn(&str, &str) + Sync,
    notify: &Observer<'_>,
) -> i32 {
    run_inner(profiles, mode, stop, report, notify, None)
}

/// Event-driven monitor. Each launch owns a fresh signal and cancellation flag.
pub fn run_signaled(profiles: &[Config], events: &MonitorEvents, notify: &Observer<'_>) -> i32 {
    run_inner(
        profiles,
        Mode::Monitor,
        events.stopped(),
        |_, _| {},
        notify,
        Some(events),
    )
}
fn run_inner(
    profiles: &[Config],
    mode: Mode,
    stop: &AtomicBool,
    report: impl Fn(&str, &str) + Sync,
    notify: &Observer<'_>,
    events: Option<&MonitorEvents>,
) -> i32 {
    // Auto has one monitor and one status. Never authenticate both zones
    // concurrently or overwrite a verified connection with another zone's error.
    if let [teaching, dorm] = profiles {
        let mut paused = [false; 2];
        let attempt = move |paused: &mut [bool; 2], initial| {
            let mut result = Err(NO_NET);
            for (i, c) in [dorm, teaching].into_iter().enumerate() {
                let Some(n) = network::select(c) else {
                    continue;
                };
                let session = Session {
                    events,
                    c,
                    n: &n,
                    stop,
                    notify,
                };
                let r = session.checked_cycle(
                    mode == Mode::Check,
                    paused[i],
                    if i == 0 { initial } else { None },
                );
                if r.is_ok() || r == Err(STOP) || stop.load(Ordering::Acquire) {
                    return r;
                }
                if r == Err(REJECT) {
                    paused[i] = true;
                }
                if result == Err(NO_NET) || matches!(r, Err(REJECT | FAKE_IP)) {
                    result = r;
                }
            }
            result
        };
        if mode != Mode::Monitor {
            let r = attempt(&mut paused, None);
            report("auto", r.unwrap_or_else(|s| s));
            return i32::from(r.is_err());
        }
        // Probe on a clock independent of the one in-flight authentication job.
        thread::scope(|scope| {
            use std::time::Instant;
            let period = Duration::from_secs(dorm.interval);
            let mut next = Instant::now();
            let mut job: Option<thread::ScopedJoinHandle<'_, ([bool; 2], R<&str>)>> = None;
            let mut verified = false;
            let mut last = "";
            let mut emit = |msg: &'static str| {
                notify(Activity::Finished(msg));
                if last != msg && msg != STOP {
                    report("auto", msg);
                    last = msg;
                }
            };
            let mut completed = false;
            while !stop.load(Ordering::Acquire) {
                if completed || (events.is_none() && job.as_ref().is_some_and(|j| j.is_finished()))
                {
                    completed = false;
                    let (flags, r) = job.take().unwrap().join().unwrap();
                    paused = flags;
                    if !verified {
                        emit(r.unwrap_or_else(|s| s));
                    }
                }
                if Instant::now() >= next {
                    next += period;
                    let probe = network::select(dorm)
                        .or_else(|| network::select(teaching))
                        .ok_or(NO_NET)
                        .and_then(|n| {
                            Session {
                                events,
                                notify,
                                c: dorm,
                                n: &n,
                                stop,
                            }
                            .probe()
                        });
                    verified = matches!(probe, Ok(Probe::Online));
                    match probe {
                        Ok(Probe::Online) => emit(ONLINE),
                        Err(e) => emit(e),
                        Ok(v) if job.is_none() => {
                            emit(OFFLINE);
                            let run = &attempt;
                            job = Some(scope.spawn(move || {
                                let _completion = monitor::Completion(events);
                                let mut flags = paused;
                                let r = run(&mut flags, Some(v));
                                (flags, r)
                            }));
                        }
                        _ => {}
                    }
                    if next <= Instant::now() {
                        next = Instant::now() + period;
                    }
                }
                if let Some(signal) = events {
                    let (check, done) = signal.wait(next.saturating_duration_since(Instant::now()));
                    completed = done;
                    if check {
                        next = Instant::now();
                    }
                } else {
                    thread::sleep(Duration::from_millis(100));
                }
            }
        });
        return 0;
    }
    let Some(c) = profiles.first() else { return 2 };
    let mut last = "";
    let mut backoff = 15;
    let mut paused = false;
    while !stop.load(Ordering::Relaxed) {
        let result = network::select(c).as_ref().ok_or(NO_NET).and_then(|n| {
            Session {
                c,
                n,
                stop,
                notify,
                events,
            }
            .cycle(mode == Mode::Check, paused)
        });
        let msg = result.unwrap_or_else(|s| s);
        if msg == STOP {
            break;
        }
        if msg == REJECT {
            paused = true
        }
        notify(Activity::Finished(msg));
        if last != msg {
            report(c.kind, msg);
            last = msg
        }
        if mode != Mode::Monitor {
            return i32::from(result.is_err());
        }
        let seconds = delay(msg, c.interval, &mut backoff);
        if let Some(signal) = events {
            if signal.wait(Duration::from_secs(seconds)).0 {
                backoff = 15;
            }
        } else if pause(stop, seconds, None).is_err() {
            break;
        }
    }
    0
}
#[test]
fn portal_name_may_differ_on_the_same_interface() {
    let ip = "10.0.0.2".parse().unwrap();
    let v = serde_json::json!({"error":"ok","user_name":"other","online_ip":"10.0.0.2"});
    assert_eq!(teaching_status(&v, "other", ip), Ok(Some(ONLINE)));
    assert_eq!(teaching_status(&v, "saved", ip), Ok(Some(ONLINE_BY_IP)));
    assert!(connected(ONLINE_BY_IP));
    assert_eq!(TrayState::from_result(ONLINE_BY_IP), TrayState::Online);
    assert_eq!(
        teaching_status(&v, "saved", "10.0.0.3".parse().unwrap()),
        Err(BAD)
    );
    let offline = serde_json::json!({"error":"not_online_error"});
    assert_eq!(teaching_status(&offline, "saved", ip), Ok(None));
}
#[test]
fn retries() {
    let mut d = 15;
    for expected in [15, 30, 60, 120, 240, 480, 900, 900] {
        assert_eq!(delay(DOWN, 60, &mut d), expected)
    }
    assert_eq!(delay(REJECT, 60, &mut d), 60);
    assert_eq!(delay(NO_NET, 60, &mut d), 30);
    assert_eq!(d, 15);
}
#[test]
fn redirects() {
    let u = Url::parse("http://10.1.1.1:801/eportal/login").unwrap();
    assert_eq!(
        redirect_hint("http://10.1.1.1:801/eportal/abc", &u),
        Probe::Dorm
    );
    assert_eq!(
        redirect_hint("http://net.szu.edu.cn/?ac_id=99", &u),
        Probe::Teaching
    );
    assert_eq!(
        redirect_hint("https://net.szu.edu.cn.example.org/", &u),
        Probe::Offline
    );
    assert!(!same_portal("http://10.1.1.1/eportal/login", &u));
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(usize)]
pub enum TrayState {
    Online = 102,
    Retry,
    Failed,
    #[default]
    Offline,
}
impl TrayState {
    pub fn from_result(msg: &str) -> Self {
        match msg {
            ONLINE | ONLINE_BY_IP | RECOVERED => Self::Online,
            NO_NET | STOP | MISSING => Self::Offline,
            OFFLINE | ACCEPTED => Self::Retry,
            _ => Self::Failed,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Online => "已连接",
            Self::Retry => "正在重连",
            Self::Failed => "登录或检测失败",
            Self::Offline => "未接入或未配置",
        }
    }
}
#[test]
fn tray_transitions() {
    use TrayState::*;
    assert_eq!(
        [NO_NET, OFFLINE, REJECT, ACCEPTED, RECOVERED, ONLINE, STOP].map(TrayState::from_result),
        [Offline, Retry, Failed, Retry, Online, Online, Offline]
    );
}
pub fn no_network(msg: &str) -> bool {
    msg == NO_NET
}
pub fn connected(msg: &str) -> bool {
    matches!(msg, ONLINE | ONLINE_BY_IP | RECOVERED)
}
/// Tray strings are separate from the CLI output.
pub fn status_zh(message: &str) -> &'static str {
    match message {
        ONLINE => "校园网已连接。",
        ONLINE_BY_IP => "校园网已连接，认证 IP 与本机匹配。",
        RECOVERED => "登录成功，校园网已连接。",
        ACCEPTED => "认证服务器已接受登录请求，尚未检测外网。",
        OFFLINE => "网络未连接或需要登录。",
        REJECT => "账号或密码被拒绝，已暂停登录。请修改配置并保存。",
        MISSING => "请填写密码并保存配置。",
        STOP => "已停止。",
        http::DOWN => "暂时无法连接认证服务器，或服务器返回了错误状态。",
        http::NO_NET => "未找到可用的网卡或网关。",
        http::BAD => "认证服务器返回了无法识别的数据。",
        http::TLS => "安全连接失败，已停止本次请求。",
        http::FAKE_IP => "校园网 DNS 连接失败，请为 net.szu.edu.cn 设置 Fake-IP 例外。",
        "Cannot verify Internet access. No login submitted." => {
            "无法确认外网连接，未提交登录请求。"
        }
        "Login accepted but Internet access has not recovered." => {
            "登录请求已被接受，但外网尚未恢复。"
        }
        _ => "网络状态未知，请稍后重试。",
    }
}
