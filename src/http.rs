use crate::network::{self, Network};
use socket2::{Domain, Socket, Type};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};
use url::Url;
use zeroize::Zeroizing;
#[cfg(any(windows, target_os = "linux"))]
mod dns;
const MAX: usize = 256 * 1024;
const CONNECT: Duration = Duration::from_secs(4);
pub const DOWN: &str = "Campus portal is temporarily unreachable.";
pub const NO_NET: &str = "Expected IPv4 interface and gateway are not connected.";
pub const BAD: &str = "Campus portal returned an unexpected response.";
pub const TLS: &str = "TLS handshake failed; no insecure fallback.";
pub const FAKE_IP: &str = "Cannot resolve net.szu.edu.cn on the selected interface (Fake-IP).";
pub type R<T> = Result<T, &'static str>;
pub struct Reply {
    pub code: u16,
    pub body: Zeroizing<String>,
    pub location: String,
}

fn bind(n: &Network, kind: Type) -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, kind, None)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::*;
        let index = n.index.to_be();
        // IP_UNICAST_IF takes the interface index in network byte order.
        if unsafe {
            setsockopt(
                s.as_raw_socket() as _,
                IPPROTO_IP,
                IP_UNICAST_IF,
                (&index as *const u32).cast(),
                4,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    #[cfg(target_os = "linux")]
    s.bind_device(Some(n.id.as_bytes()))?;
    s.bind(&SocketAddr::new(n.ip.into(), 0).into())?;
    Ok(s)
}
fn connect(n: &Network, url: &Url) -> R<TcpStream> {
    let until = Instant::now() + CONNECT;
    let addrs = url.socket_addrs(|| None).map_err(|_| DOWN)?;
    #[cfg(any(windows, target_os = "linux"))]
    let addrs = dns::portal_addresses(n, url, addrs, until)?;
    for addr in addrs.into_iter().filter(SocketAddr::is_ipv4) {
        if !network::list().contains(n) {
            return Err(NO_NET);
        }
        let s = bind(n, Type::STREAM).map_err(|_| NO_NET)?;
        if s.connect_timeout(
            &addr.into(),
            until.checked_duration_since(Instant::now()).ok_or(DOWN)?,
        )
        .is_ok()
        {
            let stream: TcpStream = s.into();
            stream.set_read_timeout(Some(CONNECT)).map_err(|_| DOWN)?;
            stream.set_write_timeout(Some(CONNECT)).map_err(|_| DOWN)?;
            return Ok(stream);
        }
    }
    Err(DOWN)
}
pub fn get(n: &Network, ua: &str, mut url: Url, params: &[(&str, &str)]) -> R<Reply> {
    let until = Instant::now() + Duration::from_secs(10);
    let tcp = connect(n, &url)?;
    let host = url.host_str().ok_or(BAD)?.to_owned();
    if !params.is_empty() {
        url.query_pairs_mut().extend_pairs(params);
    }
    let authority = &url[url::Position::BeforeHost..url::Position::AfterPort];
    let path = &url[url::Position::BeforePath..url::Position::AfterQuery];
    let referer = match (url.host_str(), url.path()) {
        (Some("172.30.255.42"), "/drcom/chkstatus") => "Referer: http://172.30.255.42/\r\n",
        (Some("172.30.255.42"), "/eportal/portal/login") => {
            "Referer: http://172.30.255.42:801/eportal/portal/login\r\n"
        }
        _ => "",
    };
    let req=Zeroizing::new(format!("GET {path} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: {ua}\r\n{referer}Accept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"));
    if url.scheme() == "https" {
        let tls = native_tls::TlsConnector::builder()
            .min_protocol_version(Some(native_tls::Protocol::Tlsv12))
            .build()
            .map_err(|_| TLS)?;
        let mut stream = tls.connect(&host, tcp).map_err(|_| TLS)?;
        exchange(&mut stream, &req, until)
    } else {
        exchange(&mut { tcp }, &req, until)
    }
}
fn exchange(io: &mut (impl Read + Write), req: &str, until: Instant) -> R<Reply> {
    io.write_all(req.as_bytes()).map_err(|_| DOWN)?;
    let mut data = Zeroizing::new(Vec::new());
    let mut buf = [0; 8192];
    loop {
        if Instant::now() >= until {
            return Err(DOWN);
        }
        let n = io.read(&mut buf).map_err(|_| DOWN)?;
        if data.len() + n > MAX {
            return Err(BAD);
        }
        data.extend_from_slice(&buf[..n]);
        if let Some(r) = parse(&data, n == 0)? {
            return Ok(r);
        }
        if n == 0 {
            return Err(BAD);
        }
    }
}
fn parse(data: &[u8], eof: bool) -> R<Option<Reply>> {
    let mut headers = [httparse::EMPTY_HEADER; 64];
    let mut res = httparse::Response::new(&mut headers);
    let httparse::Status::Complete(start) = res.parse(data).map_err(|_| BAD)? else {
        return Ok(None);
    };
    let mut body = &data[start..];
    let mut location = String::new();
    let mut length = None;
    let mut chunked = false;
    for h in res.headers.iter() {
        match h.name.to_ascii_lowercase().as_str() {
            "location" => location = String::from_utf8_lossy(h.value).into_owned(),
            "content-length" => {
                if length.is_some() {
                    return Err(BAD);
                }
                length = Some(
                    std::str::from_utf8(h.value)
                        .map_err(|_| BAD)?
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| BAD)?,
                )
            }
            "transfer-encoding" => {
                if !h.value.eq_ignore_ascii_case(b"chunked") {
                    return Err(BAD);
                }
                chunked = true
            }
            _ => {}
        }
    }
    let mut decoded = Zeroizing::new(Vec::new());
    if chunked {
        if length.is_some() {
            return Err(BAD);
        }
        loop {
            let httparse::Status::Complete((off, size)) =
                httparse::parse_chunk_size(body).map_err(|_| BAD)?
            else {
                return Ok(None);
            };
            if size > MAX as u64 {
                return Err(BAD);
            }
            let end = off + size as usize;
            if body.len() < end + 2 {
                return Ok(None);
            }
            if body[end..end + 2] != *b"\r\n" {
                return Err(BAD);
            }
            if size == 0 {
                break;
            }
            decoded.extend_from_slice(&body[off..end]);
            body = &body[end + 2..];
        }
        body = &decoded;
    } else if let Some(len) = length {
        if len > MAX {
            return Err(BAD);
        }
        if body.len() < len {
            return Ok(None);
        }
        body = &body[..len]
    } else if !eof {
        return Ok(None);
    }
    Ok(Some(Reply {
        code: res.code.ok_or(BAD)?,
        body: Zeroizing::new(String::from_utf8_lossy(body).into_owned()),
        location,
    }))
}
#[test]
fn framing() {
    let s = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n";
    assert_eq!(parse(s, false).unwrap().unwrap().body.as_str(), "abc");
    assert!(parse(&s[..s.len() - 1], false).unwrap().is_none());
    assert!(parse(
        b"HTTP/1.1 302 Found\r\nLocation: http://example.com\r\nContent-Length: 0\r\n\r\n",
        false
    )
    .unwrap()
    .unwrap()
    .location
    .contains("example"));
}
