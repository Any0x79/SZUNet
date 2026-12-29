//! Decide from the fixed gateway, never from a redirect-supplied login URL.
use super::*;
use std::{net::Ipv4Addr, time::Instant};

pub(super) const OUTSIDE: &str = "Dorm login unavailable on this network.";
pub(super) const EXTERNAL: &str = "Internet reachable, campus session not verified.";
pub(super) const SESSION: &str = "Portal session active; Internet check failed.";
pub(super) const UNCERTAIN: &str = "Cannot confirm the portal session; no login submitted.";
pub(super) const PENDING: &str = "Waiting for the portal to confirm this device.";
pub(super) const LIMIT: &str = "Portal device limit reached.";
pub(super) const PARAMS: &str = "Portal rejected request parameters.";
pub(super) const BUSY: &str = "Portal is busy; retry later.";
pub(super) const BLOCKED: &str = "Portal account restricted.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Probe {
    Online,
    Dorm,
    Teaching,
    Unknown,
}

pub(super) fn hint(location: &str, portal: &Url) -> Probe {
    if let Ok(u) = Url::parse(location) {
        if matches!(u.scheme(), "http" | "https") && u.domain() == Some(TEACHING_HOST) {
            return Probe::Teaching;
        }
        if same_portal(location, portal)
            || (eportal(portal)
                && u.origin() == status_url(portal).origin()
                && matches!(u.path(), "/" | "/a79.htm" | "/a30.htm"))
        {
            return Probe::Dorm;
        }
    }
    Probe::Unknown
}
fn eportal(u: &Url) -> bool {
    u.path().trim_end_matches('/') == "/eportal/portal/login"
}
fn status_url(portal: &Url) -> Url {
    let mut url = portal.clone();
    if url.scheme() == "http" && url.port() == Some(801) {
        let _ = url.set_port(None);
    }
    url.set_path("/drcom/chkstatus");
    url
}
fn offline(v: &Value) -> bool {
    v == 0 || v == "0" || v == false
}

// The portal can report an internal account number. A matching address is
// evidence of a session for this interface, not a claim about account ownership.
fn dorm_state(v: &Value, local: Ipv4Addr) -> R<bool> {
    if offline(&v["result"]) {
        return Ok(false);
    }
    if !one(&v["result"]) {
        return Err(UNCERTAIN);
    }
    let addr = ["v46ip", "ss5", "v4ip", "olip", "online_ip"]
        .iter()
        .filter_map(|key| field(v, key).parse::<Ipv4Addr>().ok())
        .find(|ip| !ip.is_unspecified());
    if addr == Some(local) {
        Ok(true)
    } else {
        Err(UNCERTAIN)
    }
}
pub(super) fn srun_state(v: &Value, local: Ipv4Addr, user: &str) -> R<bool> {
    if ["error", "res"]
        .iter()
        .any(|k| field(v, k).eq_ignore_ascii_case("not_online_error"))
    {
        return Ok(false);
    }
    if !success(v) {
        return Err(UNCERTAIN);
    }
    let ip = field(v, "online_ip");
    if !ip.is_empty() {
        return if ip.parse::<Ipv4Addr>() == Ok(local) {
            Ok(true)
        } else {
            Err(UNCERTAIN)
        };
    }
    if field(v, "user_name") == user {
        Ok(true)
    } else {
        Err(UNCERTAIN)
    }
}

pub(super) fn classify(v: &Value) -> R<()> {
    let code = v["ret_code"]
        .as_u64()
        .or_else(|| field(v, "ret_code").parse().ok());
    for key in [
        "error",
        "error_msg",
        "msg",
        "message",
        "msga",
        "error_prompt_zh",
        "suc_msg",
        "res",
    ] {
        let text = field(v, key).to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if has(&[
            "too many connections",
            "set_onlinet error",
            "errcode=85",
            "设备数已达",
            "设备数超过",
            "登录超过人数限制",
            "用户数超过限制",
            "终端数超",
            "账号正在使用",
            "在线数已达",
        ]) {
            return Err(LIMIT);
        }
        if has(&["欠费", "停机", "暂停使用", "禁止上网", "账户已锁定"]) {
            return Err(BLOCKED);
        }
        if has(&[
            "user dial-in so soon",
            "errcode=94",
            "系统忙",
            "系统繁忙",
            "认证超时",
            "稍后再试",
        ]) {
            return Err(BUSY);
        }
        if has(&["auth_info_error", "ac-type", "参数不完整", "参数错误"]) {
            return Err(PARAMS);
        }
        if has(&[
            "userid error1",
            "userid error2",
            "userid error3",
            "auth error99",
            "用户名或密码错误",
            "密码不正确",
        ]) {
            return Err(REJECT);
        }
    }
    if rejected(v) {
        return Err(REJECT);
    }
    match code {
        Some(998) => Err(PARAMS),
        Some(3 | 5 | 6 | 7 | 8) => Err(BUSY),
        _ => Ok(()),
    }
}
fn accepted(v: &Value) -> bool {
    one(&v["result"])
        || v["ret_code"] == 2
        || v["ret_code"] == "2"
        || matches!(
            field(v, "msg").to_ascii_lowercase().as_str(),
            "success"
                | "认证成功"
                | "登录成功"
                | "您已登录"
                | "已在线"
                | "已经在线"
                | "already online"
        )
}
impl Session<'_> {
    pub(super) fn session_status(&self) -> R<bool> {
        if self.c.kind == "teaching" {
            let v = self.json(teaching("rad_user_info"), &[("callback", "_")])?;
            return srun_state(&v, self.n.ip, &self.c.user);
        }
        if self.c.portal.host_str() == Some("172.30.255.42")
            && !matches!(self.n.ip.octets(), [172, 16..=31, _, _])
        {
            return Err(OUTSIDE);
        }
        let r = self.request(status_url(&self.c.portal), &[("callback", "dr1002")])?;
        if r.code != 200 {
            return Err(if r.code >= 500 { BUSY } else { UNCERTAIN });
        }
        let body = r.body.trim_start_matches('\u{feff}').trim();
        let v = object(body, false).ok_or(UNCERTAIN)?;
        // Only an identifiable Dr.COM response may authorize a submission.
        if !body.starts_with("dr1002(")
            && ![
                "uid",
                "v46ip",
                "ss5",
                "v4ip",
                "olip",
                "user_account",
                "online_ip",
            ]
            .iter()
            .any(|k| v.get(k).is_some())
        {
            return Err(UNCERTAIN);
        }
        dorm_state(&v, self.n.ip)
    }
    pub(super) fn dorm_login(&self) -> R<&'static str> {
        let c = self.c;
        let mut url = c.portal.clone();
        let v = if eportal(&url) {
            url.set_path("/eportal/portal/login");
            let nonce = (500 + getrandom::u32().map_err(|_| BAD)? % 10000).to_string();
            let account = if c.user.starts_with(",1,") || c.user.starts_with(",0,") {
                c.user.clone()
            } else {
                format!(",1,{}", c.user)
            };
            self.json(
                url,
                &[
                    ("callback", "dr1003"),
                    ("login_method", "1"),
                    ("user_account", &account),
                    ("user_password", &c.pass),
                    ("wlan_user_ip", &self.n.ip.to_string()),
                    ("wlan_user_ipv6", ""),
                    ("wlan_ac_ip", ""),
                    ("wlan_ac_name", ""),
                    ("jsVersion", "4.1.3"),
                    ("terminal_type", "1"),
                    ("lang", "zh-cn"),
                    ("v", &nonce),
                ],
            )?
        } else {
            self.json(
                url,
                &[("user_account", &c.user), ("user_password", &c.pass)],
            )?
        };
        if accepted(&v) {
            Ok(ACCEPTED)
        } else {
            Err(BAD)
        }
    }
    pub(super) fn legacy(&self) -> bool {
        self.c.kind == "dorm" && !eportal(&self.c.portal)
    }
}

// Per profile, never shared between teaching and dorm. Only gate credential
// submission; allow every scheduled or signalled check to inspect the network.
#[derive(Clone, Copy, Default)]
pub(super) struct Gate {
    pause: Option<&'static str>,
    retry: Option<(Instant, &'static str)>,
    failures: u32,
}
impl Gate {
    pub(super) fn ready(&self) -> R<()> {
        if let Some(reason) = self.pause {
            return Err(reason);
        }
        if let Some((until, reason)) = self.retry {
            if Instant::now() < until {
                return Err(reason);
            }
        }
        Ok(())
    }
    pub(super) fn record(&mut self, result: R<&'static str>) {
        match result {
            Ok(_) | Err(SESSION) => *self = Self::default(),
            Err(e @ (REJECT | BLOCKED | PARAMS)) => self.pause = Some(e),
            Err(e) => {
                let seconds = if e == LIMIT {
                    120
                } else {
                    15u64 << self.failures.min(4)
                };
                self.failures = self.failures.saturating_add(1);
                self.retry = Some((Instant::now() + Duration::from_secs(seconds), e));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn session_checks_address_not_display_name() {
        let ip = "172.30.1.2".parse().unwrap();
        assert_eq!(
            dorm_state(&json!({"result":1,"uid":"alias","v46ip":"172.30.1.2"}), ip),
            Ok(true)
        );
        assert_eq!(dorm_state(&json!({"result":"0"}), ip), Ok(false));
        for v in [
            json!({}),
            json!({"result":1}),
            json!({"result":1,"v46ip":"172.30.1.3"}),
        ] {
            assert_eq!(dorm_state(&v, ip), Err(UNCERTAIN));
        }
        assert_eq!(
            srun_state(
                &json!({"error":"ok","online_ip":"172.30.1.2","user_name":"alias"}),
                ip,
                "student"
            ),
            Ok(true)
        );
        assert_eq!(
            srun_state(
                &json!({"error":"ok","online_ip":"172.30.1.3","user_name":"student"}),
                ip,
                "student"
            ),
            Err(UNCERTAIN)
        );
    }
    #[test]
    fn gateway_and_zone() {
        let u = Url::parse("http://172.30.255.42:801/eportal/portal/login/").unwrap();
        assert_eq!(
            status_url(&u).as_str(),
            "http://172.30.255.42/drcom/chkstatus"
        );
        assert_eq!(hint("http://172.30.255.42/", &u), Probe::Dorm);
        assert_eq!(
            hint("https://net.szu.edu.cn/index_1.html", &u),
            Probe::Teaching
        );
        assert_eq!(hint("https://net.szu.edu.cn.invalid/", &u), Probe::Unknown);
    }
    #[test]
    fn response_classes_and_backoff() {
        for (v, expected) in [
            (json!({"msg":"too many connections"}), LIMIT),
            (json!({"msg":"userid error2"}), REJECT),
            (json!({"ret_code":"998"}), PARAMS),
            (json!({"msg":"系统繁忙"}), BUSY),
            (json!({"msg":"欠费"}), BLOCKED),
        ] {
            assert_eq!(classify(&v), Err(expected));
            let mut gate = Gate::default();
            gate.record(Err(expected));
            assert_eq!(gate.ready(), Err(expected));
            gate.retry = None;
            assert_eq!(
                gate.ready().is_err(),
                matches!(expected, REJECT | BLOCKED | PARAMS)
            );
        }
        assert!(accepted(&json!({"result":0,"ret_code":2})));
        assert_eq!(classify(&json!({"msg":"账号或密码设置帮助"})), Ok(()));
    }
}
