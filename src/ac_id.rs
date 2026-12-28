//! Discover the controller on the selected network before requesting a challenge.
use crate::{
    http::{Reply, BAD, DOWN, R},
    TEACHING_HOST,
};
use std::num::NonZeroU16;
use url::Url;

// SZU's index page uses an HTML refresh rather than a second HTTP redirect.
fn refresh(html: &str) -> Option<&str> {
    html.split('<').skip(1).find_map(|part| {
        let (tag, _) = part.split_once('>')?;
        let (name, attrs) = tag.split_once(char::is_whitespace)?;
        if !name.eq_ignore_ascii_case("meta") {
            return None;
        }
        let lower = attrs.to_ascii_lowercase();
        if !lower.contains("refresh") {
            return None;
        }
        let target = attrs[lower.find("url")? + 3..]
            .trim_start()
            .strip_prefix('=')?;
        target
            .trim_start()
            .trim_start_matches(['\'', '"'])
            .split(['\'', '"'])
            .next()
    })
}

fn controller(url: &Url) -> Option<String> {
    let mut ids = url.query_pairs().filter(|(key, _)| key == "ac_id");
    let (_, id) = ids.next()?;
    if ids.next().is_some() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(id.parse::<NonZeroU16>().ok()?.to_string())
}

pub(super) fn discover(fallback: &str, mut fetch: impl FnMut(Url) -> R<Reply>) -> R<String> {
    let mut page = Url::parse(&format!("https://{TEACHING_HOST}/")).unwrap();
    // Only the root and an optional same-origin /index_N.html may be fetched.
    // No cookies, credentials, or requests to the refresh target are needed.
    for _ in 0..2 {
        let reply = match fetch(page.clone()) {
            Ok(reply) => reply,
            Err(DOWN | BAD) => break,
            Err(e) => return Err(e),
        };
        let target = match reply.code {
            301 | 302 | 303 | 307 | 308 => reply.location.as_str(),
            200 => match refresh(&reply.body) {
                Some(target) => target,
                None => break,
            },
            _ => break,
        };
        let Ok(next) = page.join(&target.replace("&amp;", "&")) else {
            break;
        };
        if next.origin() != page.origin()
            || !next.username().is_empty()
            || next.password().is_some()
        {
            break;
        }
        if let Some(ac) = controller(&next) {
            return Ok(ac);
        }
        let index = next
            .path()
            .strip_prefix("/index_")
            .and_then(|s| s.strip_suffix(".html"));
        if !index.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            || next.query().is_some()
            || next == page
        {
            break;
        }
        page = next;
    }
    Ok(fallback.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{NO_NET, TLS};
    use zeroize::Zeroizing;

    fn page(code: u16, location: &str, body: &str) -> Reply {
        Reply {
            code,
            location: location.to_owned(),
            body: Zeroizing::new(body.to_owned()),
        }
    }

    #[test]
    fn library_refresh_and_network_change() {
        let mut paths = vec![];
        let ac = discover("1", |url| {
            paths.push(url.path().to_owned());
            Ok(match url.path() {
                "/" => page(302, "https://net.szu.edu.cn/index_1.html", ""),
                "/index_1.html" => page(200, "", r#"<meta http-equiv="Content-Type" content="text/html">
                    <meta http-equiv="refresh" content="0;url=/srun_portal_pc?ac_id=18&amp;theme=default">"#),
                _ => panic!("unexpected fetch"),
            })
        }).unwrap();
        assert_eq!(ac, "18");
        assert_eq!(paths, ["/", "/index_1.html"]);
        let ac = discover("7", |_| Ok(page(200, "", r#"<META HTTP-EQUIV='Refresh' CONTENT='0; URL = /srun_portal_pc?theme=t&amp;ac_id=42'>"#))).unwrap();
        assert_eq!(ac, "42");
        assert_eq!(
            discover("7", |_| Ok(page(302, "/srun_portal_pc?ac_id=9", ""))).unwrap(),
            "9"
        );
    }

    #[test]
    fn rejects_untrusted_or_ambiguous_redirects() {
        for target in [
            "http://net.szu.edu.cn/?ac_id=2",
            "//net.szu.edu.cn.evil.test/index_1.html",
            "https://user@net.szu.edu.cn/?ac_id=8",
            "https://net.szu.edu.cn:8443/?ac_id=8",
            "/cgi-bin/srun_portal?action=logout",
            "/index_x.html",
            "/index_1.html?other=1",
            "/?ac_id=18&ac_id=3",
            "/?ac_id=-1",
            "/?ac_id=0",
            "/?ac_id=65536",
            "/?ac_id=bad",
        ] {
            let ac = discover("5", |url| {
                assert_eq!(url.as_str(), "https://net.szu.edu.cn/");
                Ok(page(302, target, ""))
            })
            .unwrap();
            assert_eq!(ac, "5", "{target}");
        }
        assert_eq!(discover("9", |_| Err(DOWN)).unwrap(), "9");
        for error in [crate::STOP, NO_NET, TLS] {
            assert_eq!(discover("9", |_| Err(error)), Err(error));
        }
    }

    #[test]
    #[ignore = "requires campus Wi-Fi; reads the portal entry only, without credentials"]
    fn campus_entry() {
        let nets: Vec<_> = crate::network::list()
            .into_iter()
            .filter(|n| n.auto_eligible)
            .collect();
        let [n] = nets.as_slice() else {
            panic!("expected one campus adapter")
        };
        let ac = discover("", |url| crate::http::get(n, "SZU-Net", url, &[])).unwrap();
        assert!(!ac.is_empty(), "portal did not provide a controller");
        println!("ac_id={ac}");
    }
}
