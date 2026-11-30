use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket};

use crate::shm::NQPTP_CONTROL_PORT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpFamily {
    V4,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PtpPort {
    Event,
    General,
    Control,
    Custom(u16),
}

impl PtpPort {
    pub const fn as_u16(self) -> u16 {
        match self {
            Self::Event => 319,
            Self::General => 320,
            Self::Control => NQPTP_CONTROL_PORT,
            Self::Custom(port) => port,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSocketConfig {
    pub family: IpFamily,
    pub host: Option<String>,
    pub port: PtpPort,
}

#[derive(Debug)]
pub struct BoundSocket {
    pub family: IpFamily,
    pub port: PtpPort,
    pub bind_addr: SocketAddr,
    pub socket: UdpSocket,
}

#[derive(Debug)]
pub enum NetError {
    AddressResolution {
        config: OpenSocketConfig,
        source: io::Error,
    },
    AddressFamilyMismatch {
        config: OpenSocketConfig,
    },
    BindSocket {
        bind_addr: SocketAddr,
        source: io::Error,
    },
    SetNonBlocking {
        bind_addr: SocketAddr,
        source: io::Error,
    },
    Receive {
        bind_addr: SocketAddr,
        source: io::Error,
    },
}

impl core::fmt::Display for NetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::AddressResolution { config, source } => write!(
                f,
                "unable to resolve bind address for {:?}:{:?}: {source}",
                config.family, config.port
            ),
            Self::AddressFamilyMismatch { config } => write!(
                f,
                "resolved addresses do not match requested family for {:?}:{:?}",
                config.family, config.port
            ),
            Self::BindSocket { bind_addr, source } => {
                write!(f, "failed to bind UDP socket at {bind_addr}: {source}")
            }
            Self::SetNonBlocking { bind_addr, source } => {
                write!(f, "failed to set nonblocking mode at {bind_addr}: {source}")
            }
            Self::Receive { bind_addr, source } => {
                write!(f, "socket receive failure at {bind_addr}: {source}")
            }
        }
    }
}

impl std::error::Error for NetError {}

pub fn default_socket_plan() -> [OpenSocketConfig; 5] {
    [
        OpenSocketConfig {
            family: IpFamily::V4,
            host: None,
            port: PtpPort::Event,
        },
        OpenSocketConfig {
            family: IpFamily::V6,
            host: None,
            port: PtpPort::Event,
        },
        OpenSocketConfig {
            family: IpFamily::V4,
            host: None,
            port: PtpPort::General,
        },
        OpenSocketConfig {
            family: IpFamily::V6,
            host: None,
            port: PtpPort::General,
        },
        OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("localhost".to_string()),
            port: PtpPort::Control,
        },
    ]
}

pub fn bind_nonblocking_udp_sockets(
    configs: &[OpenSocketConfig],
) -> Result<Vec<BoundSocket>, NetError> {
    let mut sockets = Vec::with_capacity(configs.len());
    for config in configs {
        let bind_addr = resolve_bind_addr(config)?;
        let socket = Socket::new(
            Domain::for_address(bind_addr),
            Type::DGRAM,
            Some(Protocol::UDP),
        )
        .and_then(|socket| {
            if bind_addr.is_ipv6() {
                socket.set_only_v6(true)?;
            }
            socket.bind(&bind_addr.into())?;
            Ok(UdpSocket::from(socket))
        })
        .map_err(|source| NetError::BindSocket { bind_addr, source })?;
        socket
            .set_nonblocking(true)
            .map_err(|source| NetError::SetNonBlocking { bind_addr, source })?;
        sockets.push(BoundSocket {
            family: config.family,
            port: config.port,
            bind_addr,
            socket,
        });
    }
    Ok(sockets)
}

pub fn drain_ready_datagrams<F>(
    sockets: &[BoundSocket],
    buffer: &mut [u8],
    mut on_datagram: F,
) -> Result<(), NetError>
where
    F: FnMut(&BoundSocket, SocketAddr, &[u8]),
{
    for socket in sockets {
        loop {
            match socket.socket.recv_from(buffer) {
                Ok((size, sender)) => on_datagram(socket, sender, &buffer[..size]),
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(source) => {
                    return Err(NetError::Receive {
                        bind_addr: socket.bind_addr,
                        source,
                    });
                }
            }
        }
    }
    Ok(())
}

fn resolve_bind_addr(config: &OpenSocketConfig) -> Result<SocketAddr, NetError> {
    let port = config.port.as_u16();
    if let Some(host) = &config.host {
        let addrs = (host.as_str(), port).to_socket_addrs().map_err(|source| {
            NetError::AddressResolution {
                config: config.clone(),
                source,
            }
        })?;
        for addr in addrs {
            match (config.family, addr.ip()) {
                (IpFamily::V4, IpAddr::V4(_)) => return Ok(addr),
                (IpFamily::V6, IpAddr::V6(_)) => return Ok(addr),
                _ => {}
            }
        }
        return Err(NetError::AddressFamilyMismatch {
            config: config.clone(),
        });
    }

    Ok(match config.family {
        IpFamily::V4 => SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
        IpFamily::V6 => SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
    })
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr};

    use super::{
        BoundSocket, IpFamily, OpenSocketConfig, PtpPort, bind_nonblocking_udp_sockets,
        drain_ready_datagrams,
    };

    #[test]
    fn binds_nonblocking_ipv4_socket() {
        let sockets = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("127.0.0.1".to_string()),
            port: PtpPort::Custom(0),
        }])
        .expect("socket bind should succeed");

        assert_eq!(sockets.len(), 1);
        assert_eq!(sockets[0].family, IpFamily::V4);
        assert_eq!(sockets[0].port, PtpPort::Custom(0));
    }

    #[test]
    fn binds_ipv4_and_ipv6_on_same_port() {
        let first = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: None,
            port: PtpPort::Custom(0),
        }])
        .expect("IPv4 bind");
        let port = first[0].socket.local_addr().expect("local address").port();
        let second = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V6,
            host: None,
            port: PtpPort::Custom(port),
        }])
        .expect("IPv6-only bind on same port");
        assert_eq!(
            second[0].socket.local_addr().expect("local address").port(),
            port
        );
    }

    #[test]
    fn drains_received_datagrams_from_monitored_socket() {
        let sockets = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("127.0.0.1".to_string()),
            port: PtpPort::Custom(0),
        }])
        .expect("socket bind should succeed");
        let local = sockets[0]
            .socket
            .local_addr()
            .expect("local addr should be available");

        let sender = std::net::UdpSocket::bind("127.0.0.1:0").expect("sender bind");
        sender
            .send_to(b"ptp-sync", local)
            .expect("send should succeed");

        let mut seen: Vec<(IpAddr, Vec<u8>)> = Vec::new();
        let mut buffer = [0u8; 64];
        drain_ready_datagrams(&sockets, &mut buffer, |_: &BoundSocket, from, payload| {
            seen.push((from.ip(), payload.to_vec()));
        })
        .expect("draining datagrams should succeed");

        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(seen[0].1, b"ptp-sync");
    }

    #[test]
    fn reports_bind_error_for_in_use_socket() {
        let first = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("127.0.0.1".to_string()),
            port: PtpPort::Custom(0),
        }])
        .expect("first socket bind should succeed");
        let occupied_port = first[0]
            .socket
            .local_addr()
            .expect("local addr should be available")
            .port();

        let err = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("127.0.0.1".to_string()),
            port: PtpPort::Custom(occupied_port),
        }])
        .expect_err("second bind on occupied port should fail");

        assert!(matches!(err, super::NetError::BindSocket { .. }));
    }

    #[test]
    fn reports_address_resolution_error_for_unknown_host() {
        let err = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V4,
            host: Some("no-such-host.invalid".to_string()),
            port: PtpPort::Custom(0),
        }])
        .expect_err("unknown host should fail resolution");
        assert!(matches!(err, super::NetError::AddressResolution { .. }));
    }

    #[test]
    fn reports_address_family_mismatch_for_host() {
        let err = bind_nonblocking_udp_sockets(&[OpenSocketConfig {
            family: IpFamily::V6,
            host: Some("127.0.0.1".to_string()),
            port: PtpPort::Custom(0),
        }])
        .expect_err("IPv4-only host should not resolve for IPv6 family");
        assert!(matches!(err, super::NetError::AddressFamilyMismatch { .. }));
    }
}
