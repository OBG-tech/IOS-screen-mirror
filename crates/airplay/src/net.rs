//! Socket helpers: dual-stack binding with port fallback (§4.1, §4.2).

use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, TcpListener, UdpSocket};

/// Range searched when the preferred port is taken.
pub const PORT_MIN: u16 = 7000;
pub const PORT_MAX: u16 = 7199;

/// Where sockets bind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindScope {
    /// `[::]` with `IPV6_V6ONLY = 0`: all interfaces, IPv4 and IPv6.
    DualStackAny,
    /// A single local address (user selected a specific interface).
    Addr(IpAddr),
}

fn new_socket(scope: BindScope, ty: Type, proto: Protocol) -> io::Result<(Socket, IpAddr)> {
    match scope {
        BindScope::DualStackAny => {
            let s = Socket::new(Domain::IPV6, ty, Some(proto))?;
            s.set_only_v6(false)?;
            Ok((s, IpAddr::V6(Ipv6Addr::UNSPECIFIED)))
        }
        BindScope::Addr(ip) => {
            let d = if ip.is_ipv4() {
                Domain::IPV4
            } else {
                Domain::IPV6
            };
            Ok((Socket::new(d, ty, Some(proto))?, ip))
        }
    }
}

pub fn bind_tcp(scope: BindScope, port: u16) -> io::Result<TcpListener> {
    let (s, ip) = new_socket(scope, Type::STREAM, Protocol::TCP)?;
    // No SO_REUSEADDR: we want a clean "in use" error so we can move on to
    // the next port instead of sharing it with another receiver.
    s.bind(&SocketAddr::new(ip, port).into())?;
    s.listen(16)?;
    Ok(s.into())
}

pub fn bind_udp(scope: BindScope, port: u16) -> io::Result<UdpSocket> {
    let (s, ip) = new_socket(scope, Type::DGRAM, Protocol::UDP)?;
    // Audio bursts: 256 KiB receive buffer avoids drops while the thread is descheduled.
    let _ = s.set_recv_buffer_size(256 * 1024);
    s.bind(&SocketAddr::new(ip, port).into())?;
    Ok(s.into())
}

/// Try `preferred`, then every port in `PORT_MIN..=PORT_MAX` not in `taken`.
pub fn bind_with_fallback<T>(
    preferred: u16,
    taken: &[u16],
    mut bind: impl FnMut(u16) -> io::Result<T>,
) -> io::Result<(T, u16)> {
    let candidates =
        std::iter::once(preferred).chain((PORT_MIN..=PORT_MAX).filter(move |p| *p != preferred));
    let mut last = None;
    for p in candidates {
        if taken.contains(&p) {
            continue;
        }
        match bind(p) {
            Ok(t) => return Ok((t, p)),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::AddrInUse, "no free port")))
}

/// Strip IPv4-mapped IPv6 so peers are logged / keyed consistently.
pub fn canonical_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_skips_busy() {
        let (_a, pa) =
            bind_with_fallback(0, &[], |p| bind_udp(BindScope::DualStackAny, p)).unwrap();
        let _ = pa;
        let (x, p) = bind_with_fallback(7000, &[7000, 7001], |p| {
            if p == 7002 {
                Ok(p)
            } else {
                Err(io::Error::other("busy"))
            }
        })
        .unwrap();
        assert_eq!((x, p), (7002, 7002));
    }
}
