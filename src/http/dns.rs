//! A TUN's synthetic address cannot be used on a socket bound to campus Wi-Fi.
//! Only retry the fixed HTTPS portal name, never arbitrary probes or redirects.
use super::{bind, Network, SocketAddr, Type, Url, FAKE_IP, NO_NET, R};
use crate::{network, TEACHING_HOST};
use simple_dns::{rdata::RData, Name, Packet, PacketFlag, Question, CLASS, OPCODE, RCODE, TYPE};
use std::{
    net::{Ipv4Addr, UdpSocket},
    time::{Duration, Instant},
};

fn synthetic(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [198, 18 | 19, ..])
}

pub(super) fn portal_addresses(
    n: &Network,
    url: &Url,
    mut addrs: Vec<SocketAddr>,
    until: Instant,
) -> R<Vec<SocketAddr>> {
    if url.scheme() != "https" || url.domain() != Some(TEACHING_HOST) {
        return Ok(addrs);
    }
    let mut fake = false;
    addrs.retain(|addr| match addr {
        SocketAddr::V4(v4) if synthetic(*v4.ip()) => {
            fake = true;
            false
        }
        _ => true,
    });
    // A real system DNS answer can also mix campus and public addresses.
    addrs.sort_by_key(|addr| !matches!(addr, SocketAddr::V4(v4) if v4.ip().is_private()));
    if !fake || addrs.iter().any(SocketAddr::is_ipv4) {
        return Ok(addrs);
    }

    let port = url.port_or_known_default().ok_or(FAKE_IP)?;
    for server in network::dns_servers(n)
        .into_iter()
        .filter(|ip| network::valid(*ip) && !synthetic(*ip))
        .take(3)
    {
        let remaining = until.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        if !network::list().contains(n) {
            return Err(NO_NET);
        }
        let socket: UdpSocket = bind(n, Type::DGRAM).map_err(|_| NO_NET)?.into();
        if let Some(mut ips) = query(socket, server, remaining.min(Duration::from_millis(800))) {
            // Campus DNS also returns public addresses unreachable before login.
            ips.sort_by_key(|ip| !ip.is_private());
            return Ok(ips
                .into_iter()
                .map(|ip| SocketAddr::from((ip, port)))
                .collect());
        }
    }
    Err(FAKE_IP)
}

fn query(socket: UdpSocket, server: Ipv4Addr, timeout: Duration) -> Option<Vec<Ipv4Addr>> {
    let id = getrandom::u32().ok()? as u16;
    let name = Name::new(TEACHING_HOST).ok()?;
    let mut request = Packet::new_query(id);
    request.set_flags(PacketFlag::RECURSION_DESIRED);
    request.questions.push(Question::new(
        name.clone(),
        TYPE::A.into(),
        CLASS::IN.into(),
        false,
    ));
    // A connected UDP socket only accepts replies from this resolver.
    socket.connect((server, 53)).ok()?;
    socket.set_read_timeout(Some(timeout)).ok()?;
    socket.set_write_timeout(Some(timeout)).ok()?;
    socket.send(&request.build_bytes_vec().ok()?).ok()?;
    let mut buf = [0; 1500];
    let size = socket.recv(&mut buf).ok()?;
    answers(&buf[..size], id, &name)
}

fn answers(bytes: &[u8], id: u16, name: &Name<'_>) -> Option<Vec<Ipv4Addr>> {
    let reply = Packet::parse(bytes).ok()?;
    let [q] = reply.questions.as_slice() else {
        return None;
    };
    if reply.id() != id
        || !reply.has_flags(PacketFlag::RESPONSE)
        || reply.has_flags(PacketFlag::TRUNCATION)
        || reply.opcode() != OPCODE::StandardQuery
        || reply.rcode() != RCODE::NoError
        || q.qname != *name
        || q.qtype != TYPE::A.into()
        || q.qclass != CLASS::IN.into()
    {
        return None;
    }
    let ips: Vec<_> = reply
        .answers
        .into_iter()
        .filter_map(|rr| match rr.rdata {
            RData::A(a) if rr.name == *name && rr.class == CLASS::IN => Some(Ipv4Addr::from(a)),
            _ => None,
        })
        .filter(|ip| network::valid(*ip) && !synthetic(*ip))
        .collect();
    (!ips.is_empty()).then_some(ips)
}

#[test]
fn validates_portal_answers() {
    use simple_dns::ResourceRecord;
    let name = Name::new(TEACHING_HOST).unwrap();
    let mut reply = Packet::new_reply(17);
    reply.questions.push(Question::new(
        name.clone(),
        TYPE::A.into(),
        CLASS::IN.into(),
        false,
    ));
    let record = |host, ip: Ipv4Addr| ResourceRecord::new(host, CLASS::IN, 60, RData::A(ip.into()));
    let campus = Ipv4Addr::new(172, 31, 1, 10);
    reply.answers.extend([
        record(Name::new("unrelated.test").unwrap(), campus),
        record(name.clone(), Ipv4Addr::new(198, 18, 0, 50)),
        record(name.clone(), Ipv4Addr::new(198, 19, 255, 255)),
        record(name.clone(), Ipv4Addr::LOCALHOST),
    ]);
    assert!(answers(&reply.build_bytes_vec().unwrap(), 17, &name).is_none());
    reply.answers.push(record(name.clone(), campus));
    let bytes = reply.build_bytes_vec_compressed().unwrap();
    assert_eq!(answers(&bytes, 17, &name), Some(vec![campus]));
    assert!(answers(&bytes, 18, &name).is_none());
    assert!(answers(&bytes, 17, &Name::new("other.test").unwrap()).is_none());
    assert!(answers(&bytes[..bytes.len() - 1], 17, &name).is_none());
    reply.set_flags(PacketFlag::TRUNCATION);
    assert!(answers(&reply.build_bytes_vec().unwrap(), 17, &name).is_none());
}

#[test]
fn mixed_dns_prefers_campus_only_for_portal() {
    let network = Network {
        id: String::new(),
        ip: Ipv4Addr::LOCALHOST,
        gateway: Ipv4Addr::LOCALHOST,
        index: 0,
        auto_eligible: false,
    };
    let public = SocketAddr::from(([203, 0, 113, 8], 443));
    let campus = SocketAddr::from(([172, 31, 1, 10], 443));
    let fake = SocketAddr::from(([198, 18, 0, 53], 443));
    let resolve = |url: &str| {
        portal_addresses(
            &network,
            &Url::parse(url).unwrap(),
            vec![public, fake, campus],
            Instant::now(),
        )
        .unwrap()
    };
    assert_eq!(resolve("https://net.szu.edu.cn/"), [campus, public]);
    assert_eq!(resolve("https://example.com/"), [public, fake, campus]);
}
