use crate::config::Config;
use std::net::Ipv4Addr;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub id: String,
    pub ip: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub index: u32,
    pub auto_eligible: bool,
}
pub(crate) fn valid(ip: Ipv4Addr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
}
fn choose(list: Vec<Network>, id: &str) -> Option<Network> {
    let mut candidates = list.into_iter().filter(|n| {
        if id == "auto" {
            n.auto_eligible
        } else {
            n.id == id
        }
    });
    let first = candidates.next()?;
    if candidates.any(|n| n.id != first.id) {
        None
    } else {
        Some(first)
    }
}
pub fn select(c: &Config) -> Option<Network> {
    choose(list(), &c.interface)
}

#[cfg(windows)]
use windows_sys::Win32::{NetworkManagement::IpHelper::*, Networking::WinSock::*};

#[cfg(windows)]
unsafe fn addr(p: *const SOCKADDR) -> Option<Ipv4Addr> {
    if p.is_null() || (*p).sa_family != AF_INET {
        return None;
    }
    let raw = (*p.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr;
    Some(Ipv4Addr::from(raw.to_ne_bytes())).filter(|v| valid(*v))
}

#[cfg(windows)]
fn for_each_adapter(mut visit: impl FnMut(&IP_ADAPTER_ADDRESSES_LH, u32, &str)) {
    let mut size = 16384;
    // The linked lists and strings returned by IP Helper live in this aligned buffer.
    for _ in 0..3 {
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let mut ptr = buf.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        unsafe {
            match GetAdaptersAddresses(
                AF_INET as _,
                GAA_FLAG_INCLUDE_GATEWAYS,
                std::ptr::null(),
                ptr,
                &mut size,
            ) {
                111 => continue,
                0 => {}
                _ => break,
            }
            while let Some(a) = ptr.as_ref() {
                ptr = a.Next;
                let index = a.Anonymous1.Anonymous.IfIndex;
                if index == 0 || a.OperStatus != 1 || a.IfType == 24 || a.AdapterName.is_null() {
                    continue;
                }
                let id = std::ffi::CStr::from_ptr(a.AdapterName.cast()).to_string_lossy();
                visit(a, index, &id);
            }
        }
        break;
    }
}

#[cfg(windows)]
pub fn list() -> Vec<Network> {
    let mut out = vec![];
    for_each_adapter(|a, index, id| unsafe {
        let mut gw = a.FirstGatewayAddress;
        while let Some(g) = gw.as_ref() {
            gw = g.Next;
            let Some(gateway) = addr(g.Address.lpSockaddr) else {
                continue;
            };
            let mut unicast = a.FirstUnicastAddress;
            while let Some(u) = unicast.as_ref() {
                unicast = u.Next;
                if u.DadState != 4 {
                    continue;
                }
                if let Some(ip) = addr(u.Address.lpSockaddr) {
                    out.push(Network {
                        id: id.to_string(),
                        // Read the current gateway, not the address of the DHCP server.
                        auto_eligible: a.Anonymous2.Flags & IP_ADAPTER_DHCP_ENABLED != 0
                            && u.PrefixOrigin == IpPrefixOriginDhcp,
                        index,
                        ip,
                        gateway,
                    })
                }
            }
        }
    });
    out
}

#[cfg(windows)]
pub(crate) fn dns_servers(n: &Network) -> Vec<Ipv4Addr> {
    let mut out = vec![];
    for_each_adapter(|a, index, id| {
        if n.index == index && n.id == id {
            // The addresses share the adapter buffer's lifetime.
            let mut ptr = a.FirstDnsServerAddress;
            unsafe {
                while let Some(server) = ptr.as_ref() {
                    ptr = server.Next;
                    out.extend(addr(server.Address.lpSockaddr));
                }
            }
        }
    });
    out
}

#[cfg(target_os = "linux")]
pub(crate) fn dns_servers(_: &Network) -> Vec<Ipv4Addr> {
    std::fs::read_to_string("/etc/resolv.conf")
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut words = line.split_ascii_whitespace();
            if words.next()? != "nameserver" {
                return None;
            }
            words.next()?.parse().ok()
        })
        .collect()
}

#[cfg(unix)]
pub fn list() -> Vec<Network> {
    let mut out = vec![];
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    for line in std::fs::read_to_string("/proc/net/route")
        .unwrap_or_default()
        .lines()
    {
        let row: Vec<_> = line.split_whitespace().collect();
        if row.len() < 4
            || row[1] != "00000000"
            || u32::from_str_radix(row[3], 16).unwrap_or(0) & 3 != 3
        {
            continue;
        }
        let Ok(raw) = u32::from_str_radix(row[2], 16) else {
            continue;
        };
        let gateway = Ipv4Addr::from(raw.to_ne_bytes());
        for a in &interfaces {
            if let std::net::IpAddr::V4(ip) = a.ip() {
                if a.name == row[0] && valid(ip) && valid(gateway) {
                    out.push(Network {
                        id: a.name.clone(),
                        ip,
                        gateway,
                        auto_eligible: true, // Linux default routes do not expose lease origin here.
                        index: a.index.unwrap_or_default(),
                    })
                }
            }
        }
    }
    out
}
#[test]
fn ambiguous() {
    let n = Network {
        id: "a".into(),
        index: 1,
        auto_eligible: true,
        ip: "10.0.0.2".parse().unwrap(),
        gateway: "10.0.0.1".parse().unwrap(),
    };
    let m = Network {
        id: "b".into(),
        ..n.clone()
    };
    let vpn = Network {
        auto_eligible: false,
        ..m.clone()
    };
    assert_eq!(
        choose(vec![vpn.clone(), n.clone()], "auto"),
        Some(n.clone())
    );
    assert!(choose(vec![vpn], "auto").is_none());
    let renewed = Network {
        gateway: "10.0.1.1".parse().unwrap(),
        ..n.clone()
    };
    assert_eq!(choose(vec![renewed.clone()], "auto"), Some(renewed));
    assert!(choose(vec![n.clone(), m.clone()], "auto").is_none());
    assert_eq!(choose(vec![n.clone(), m], "a"), Some(n))
}
