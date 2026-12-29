mod ac_id;
mod portal;
use portal::*;
const TEACHING_HOST: &str = "net.szu.edu.cn";
mod auth;
pub mod config;
mod diagnostic;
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
fn teaching(path: &str) -> Url {
    Url::parse(&format!("https://net.szu.edu.cn/cgi-bin/{path}")).unwrap()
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
impl Session<'_> {
    fn request(&self, url: Url, args: &[(&str, &str)]) -> R<Reply> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(STOP);
        }
        let response = http::get(self.n, &self.c.ua, url, args);
        match &response {
            Ok(r) => self.c.trace(format_args!("HTTP {}", r.code)),
            Err(e) => self.c.trace(format_args!("请求失败 {}", status_zh(e))),
        }
        response
    }
    fn json(&self, url: Url, args: &[(&str, &str)]) -> R<Value> {
        let r = self.request(url, args)?;
        if !(200..300).contains(&r.code) {
            return Err(DOWN);
        }
        let obj = object(&r.body, self.c.kind == "teaching").ok_or(BAD)?;
        classify(&obj)?;
        Ok(obj)
    }
    fn probe(&self) -> R<Probe> {
        let result = self.probe_http();
        self.c.trace(format_args!("外网探测 {result:?}"));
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
            Err(DOWN) => return Ok(Probe::Unknown),
            r => r?,
        };
        Ok(if r.code == c.status && r.body.trim() == c.body {
            Probe::Online
        } else if (300..400).contains(&r.code) {
            hint(&r.location, &c.portal)
        } else {
            Probe::Unknown
        })
    }
    fn login(&self) -> R<&'static str> {
        let c = self.c;
        if c.pass.is_empty() {
            return Err(MISSING);
        }
        if c.kind == "dorm" {
            return self.dorm_login();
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
    // Automatic selection is read-only until one zone has positively identified
    // this session. A failed submission must never fall through to the other zone.
    fn authenticate(&self, gate: &mut Gate) -> R<&'static str> {
        gate.ready()?;
        if self.c.pass.is_empty() {
            return Err(MISSING);
        }
        (self.notify)(Activity::Authenticating);
        self.c.trace(format_args!("开始认证"));
        let outcome = self.login();
        self.c.trace(format_args!(
            "认证响应 {}",
            status_zh(outcome.unwrap_or_else(|e| e))
        ));
        let result = match outcome {
            Ok(_) | Err(DOWN | BAD | BUSY) => self.verify_login(outcome),
            other => other,
        };
        gate.record(result);
        result
    }
    fn verify_login(&self, ack: R<&'static str>) -> R<&'static str> {
        // A 503 or lost reply can precede publication of a valid session.
        // These retries are read-only. Never repeat a login inside this loop.
        let mut active = false;
        for secs in [1, 2, 4, 8] {
            pause(self.stop, secs, self.events)?;
            active = if self.legacy() {
                ack.is_ok()
            } else {
                match self.session_status() {
                    Ok(on) => on,
                    Err(e @ (STOP | NO_NET | TLS)) => return Err(e),
                    Err(_) => false,
                }
            };
            if active && self.probe()? == Probe::Online {
                return Ok(RECOVERED);
            }
        }
        if active && !self.legacy() {
            return Err(SESSION);
        }
        Err(ack.err().unwrap_or(PENDING))
    }
    fn checked_cycle(
        &self,
        check: bool,
        gate: &mut Gate,
        probe: Probe,
        active: bool,
    ) -> R<&'static str> {
        if active {
            return if probe == Probe::Online {
                Ok(ONLINE)
            } else {
                Err(SESSION)
            };
        }
        if probe == Probe::Online {
            return Ok(EXTERNAL);
        }
        if check {
            return Err(OFFLINE);
        }
        self.authenticate(gate)
    }
}

fn attempt(
    profiles: &[Config],
    check: bool,
    gates: &mut [Gate; 2],
    initial: Option<(Network, Probe)>,
    events: Option<&MonitorEvents>,
    stop: &AtomicBool,
    notify: &Observer<'_>,
) -> R<&'static str> {
    let mut fallback = NO_NET;
    let mut previous = initial;
    for (i, c) in profiles.iter().rev().enumerate() {
        let Some(n) = network::select(c) else {
            continue;
        };
        let s = Session {
            events,
            c,
            n: &n,
            stop,
            notify,
        };
        let probe = match &previous {
            Some((net, probe)) if net == &n => *probe,
            _ => s.probe()?,
        };
        previous = Some((n.clone(), probe));
        let dorm = c.kind == "dorm";
        if (dorm && probe == Probe::Teaching) || (!dorm && probe == Probe::Dorm) {
            fallback = UNCERTAIN;
            continue;
        }
        if probe == Probe::Online && !check {
            return Ok(ONLINE);
        }
        let status = if s.legacy() {
            if probe == Probe::Dorm {
                Ok(false)
            } else {
                Err(UNCERTAIN)
            }
        } else {
            s.session_status()
        };
        c.trace(format_args!("会话检查 {status:?}"));
        if let Err(e) = status {
            if matches!(e, STOP | NO_NET | TLS) {
                return Err(e);
            }
            if probe == Probe::Online {
                return if profiles.len() == 1 && !s.legacy() {
                    Err(e)
                } else {
                    Ok(EXTERNAL)
                };
            }
            if dorm && probe == Probe::Unknown && profiles.len() == 2 {
                fallback = e;
                continue;
            }
            return Err(e);
        }
        if !dorm
            && profiles.len() == 2
            && fallback != NO_NET
            && probe == Probe::Unknown
            && status == Ok(false)
        {
            // A reachable SRun server alone does not identify this LAN.
            return Err(UNCERTAIN);
        }
        return s.checked_cycle(check, &mut gates[i], probe, status?);
    }
    Err(fallback)
}

fn delay(msg: &str, normal: u64, backoff: &mut u64) -> u64 {
    if matches!(
        msg,
        ONLINE | EXTERNAL | SESSION | RECOVERED | ACCEPTED | REJECT | MISSING | NO_NET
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
/// Read-only connectivity and session check. No authentication or config writes.
pub fn check_access(profiles: &[Config]) -> R<(Network, &'static str)> {
    let n = profiles
        .iter()
        .rev()
        .find_map(network::select)
        .ok_or(NO_NET)?;
    let stop = AtomicBool::new(false);
    let msg = attempt(
        profiles,
        true,
        &mut [Gate::default(); 2],
        None,
        None,
        &stop,
        &|_| {},
    )
    .unwrap_or_else(|e| e);
    profiles[0].trace(format_args!("手动检测 {}", status_zh(msg)));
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
        let mut gates = [Gate::default(); 2];
        let run_attempt = move |gates: &mut [Gate; 2], initial| {
            attempt(
                profiles,
                mode == Mode::Check,
                gates,
                initial,
                events,
                stop,
                notify,
            )
        };
        if mode != Mode::Monitor {
            let r = run_attempt(&mut gates, None);
            dorm.trace(format_args!(
                "自动模式 {}",
                status_zh(r.unwrap_or_else(|e| e))
            ));
            report("auto", r.unwrap_or_else(|s| s));
            return i32::from(r.is_err());
        }
        // Probe on a clock independent of the one in-flight authentication job.
        thread::scope(|scope| {
            use std::time::Instant;
            let period = Duration::from_secs(dorm.interval);
            let mut next = Instant::now();
            let mut job: Option<thread::ScopedJoinHandle<'_, ([Gate; 2], R<&str>)>> = None;
            let mut verified = false;
            let mut last = "";
            let mut emit = |msg: &'static str| {
                dorm.trace(format_args!("自动模式 {}", status_zh(msg)));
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
                    gates = flags;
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
                            .map(|p| (n, p))
                        });
                    verified = matches!(probe, Ok((_, Probe::Online)));
                    match probe {
                        Ok((_, Probe::Online)) => emit(ONLINE),
                        Err(e) => emit(e),
                        Ok(v) if job.is_none() => {
                            emit(OFFLINE);
                            let run = &run_attempt;
                            job = Some(scope.spawn(move || {
                                let _completion = monitor::Completion(events);
                                let mut flags = gates;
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
    let mut gates = [Gate::default(); 2];
    while !stop.load(Ordering::Relaxed) {
        let result = attempt(
            profiles,
            mode == Mode::Check,
            &mut gates,
            None,
            events,
            stop,
            notify,
        );
        let msg = result.unwrap_or_else(|s| s);
        if msg == STOP {
            break;
        }
        notify(Activity::Finished(msg));
        c.trace(format_args!("结果 {}", status_zh(msg)));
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
    assert!(same_portal("http://10.1.1.1:801/eportal/abc", &u));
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
            ONLINE | EXTERNAL | RECOVERED => Self::Online,
            NO_NET | STOP | MISSING => Self::Offline,
            OFFLINE | ACCEPTED | PENDING | BUSY | UNCERTAIN | SESSION => Self::Retry,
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
    matches!(msg, ONLINE | EXTERNAL | RECOVERED)
}
/// Tray strings are separate from the CLI output.
pub fn status_zh(message: &str) -> &'static str {
    match message {
        ONLINE => "校园网已连接。",
        RECOVERED => "登录成功，校园网已连接。",
        ACCEPTED => "认证服务器已接受登录请求，尚未检测外网。",
        OFFLINE => "网络未连接或需要登录。",
        REJECT => "账号或密码被拒绝，已暂停登录。请修改配置并保存。",
        OUTSIDE => "当前网卡不在宿舍校园网段，未提交登录。",
        EXTERNAL => "外网可用，校园网会话未确认。",
        SESSION => "本机已认证，外网暂时不可用，未重复登录。",
        PENDING => "正在等待网关确认本机会话。",
        UNCERTAIN => "暂时无法确认本机会话，稍后复查。",
        LIMIT => "在线设备数已达上限，稍后复查。",
        PARAMS => "认证参数不匹配，已暂停登录。",
        BUSY => "认证服务繁忙，稍后复查。",
        BLOCKED => "账号受限，请检查校园网账号状态。",
        FAKE_IP => "教学区域名解析异常，请检查代理设置。",
        MISSING => "请填写密码并保存配置。",
        STOP => "已停止。",
        http::DOWN => "暂时无法连接认证服务器，或服务器返回了错误状态。",
        http::NO_NET => "未找到可用的网卡或网关。",
        http::BAD => "认证服务器返回了无法识别的数据。",
        http::TLS => "安全连接失败，已停止本次请求。",
        "Cannot verify Internet access. No login submitted." => {
            "无法确认外网连接，未提交登录请求。"
        }
        "Login accepted but Internet access has not recovered." => {
            "登录请求已被接受，但外网尚未恢复。"
        }
        _ => "网络状态未知，请稍后重试。",
    }
}
