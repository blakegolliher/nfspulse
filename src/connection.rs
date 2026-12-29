//! Opening TCP connections to a server.
//!
//! Every RPC connection nfspulse makes is opened here, so that all of them
//! share the socket options that the measurements depend on.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

/// Highest port that Unix reserves for privileged processes.
const HIGHEST_RESERVED_PORT: u16 = 1023;

/// Lowest source port that `--reserved-port` tries. The ports below 512 are
/// where the well-known services live, so clients that need a reserved port
/// by custom take theirs from the upper half of the range.
const LOWEST_RESERVED_SOURCE_PORT: u16 = 512;

/// Which local port a connection is made from.
///
/// Many NFS servers answer MOUNT and NFS requests only if they come from a
/// port below 1024. On Unix only root can use such a port, so the server
/// takes it as a sign that the request comes from the client's operating
/// system and not from an ordinary user's program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourcePort {
    /// Whichever port the kernel picks, which is one above 1023.
    Ephemeral,
    /// A port below 1024. This needs root or `CAP_NET_BIND_SERVICE`.
    Reserved,
}

/// Opens a TCP connection to `address` for RPC traffic.
///
/// `timeout` bounds both the connection attempt and, afterwards, how long sent
/// data may stay unacknowledged before the kernel gives the connection up.
///
/// # Errors
///
/// Returns a [`ConnectError`] if the socket cannot be created or configured,
/// if no reserved source port can be had when one is asked for, or if the
/// server does not accept the connection within `timeout`.
pub fn connect(
    address: SocketAddr,
    timeout: Duration,
    source_port: SourcePort,
) -> Result<TcpStream, ConnectError> {
    let socket = prepare_socket(address, timeout, source_port).map_err(|source| ConnectError {
        address,
        step: ConnectStep::PrepareSocket,
        source,
    })?;
    socket
        .connect_timeout(&SockAddr::from(address), timeout)
        .map_err(|source| ConnectError {
            address,
            step: ConnectStep::Connect,
            source,
        })?;
    Ok(TcpStream::from(socket))
}

/// Creates the socket for a connection to `address` and sets its options.
fn prepare_socket(
    address: SocketAddr,
    timeout: Duration,
    source_port: SourcePort,
) -> io::Result<Socket> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;
    if source_port == SourcePort::Reserved {
        bind_reserved_port(&socket, address)?;
    }

    // Without TCP_NODELAY the kernel may hold a small request back until the
    // previous one is acknowledged (Nagle's algorithm). Probes are small and
    // overlap, so that wait would be measured as server latency.
    socket.set_tcp_nodelay(true)?;

    // If the server vanishes without closing the connection, the kernel keeps
    // retransmitting with a delay that doubles up to two minutes, and reports
    // nothing to the application for a quarter of an hour. Once the server is
    // back, the connection would stay stuck until the next retransmission,
    // and the display would blame the server for the client's own backoff.
    // TCP_USER_TIMEOUT makes the kernel fail the connection after `timeout`
    // without an acknowledgement, so the prober can reconnect at once. A
    // server that acknowledges but answers slowly is not affected.
    socket.set_tcp_user_timeout(Some(timeout))?;
    Ok(socket)
}

/// Binds `socket` to a free port below 1024, on the wildcard address of the
/// family that `server` belongs to.
fn bind_reserved_port(socket: &Socket, server: SocketAddr) -> io::Result<()> {
    let any_address = match server {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    // The kernel only picks a port by itself from the range above 1023, so
    // the candidates are tried one by one, from the top down.
    for port in (LOWEST_RESERVED_SOURCE_PORT..=HIGHEST_RESERVED_PORT).rev() {
        let local_address = SockAddr::from(SocketAddr::new(any_address, port));
        match socket.bind(&local_address) {
            Ok(()) => return Ok(()),
            // Another socket has this port. The next one may be free.
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "a source port below 1024 needs root or the CAP_NET_BIND_SERVICE capability; \
                     run nfspulse with sudo, or drop --reserved-port",
                ));
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        format!(
            "every source port from {LOWEST_RESERVED_SOURCE_PORT} to {HIGHEST_RESERVED_PORT} is \
             in use; probe fewer endpoints at once, or drop --reserved-port"
        ),
    ))
}

/// The two steps of opening a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectStep {
    /// Creating the local socket, setting its options, and binding a
    /// reserved port if one was asked for. A failure here is a problem on
    /// this machine, and the server has not been contacted.
    PrepareSocket,
    /// The TCP handshake with the server. A failure here means the server
    /// is out of reach or does not listen.
    Connect,
}

/// The error returned when a connection cannot be opened.
#[derive(Debug)]
pub struct ConnectError {
    /// The address that was being connected to.
    pub address: SocketAddr,
    /// The step that failed.
    pub step: ConnectStep,
    /// What the operating system reported.
    pub source: io::Error,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.step {
            ConnectStep::PrepareSocket => write!(
                formatter,
                "cannot set up a socket to reach {}: {}",
                self.address, self.source
            ),
            ConnectStep::Connect => write!(
                formatter,
                "cannot connect to {}: {}",
                self.address, self.source
            ),
        }
    }
}

impl Error for ConnectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    fn connect_from_any_port(address: SocketAddr) -> Result<TcpStream, ConnectError> {
        connect(address, TEST_TIMEOUT, SourcePort::Ephemeral)
    }

    #[test]
    fn connects_with_nagle_disabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = connect_from_any_port(listener.local_addr().unwrap()).unwrap();
        assert!(
            stream.nodelay().unwrap(),
            "TCP_NODELAY must be set on every RPC connection"
        );
    }

    #[test]
    fn sets_the_user_timeout_to_the_probe_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = connect_from_any_port(listener.local_addr().unwrap()).unwrap();
        let socket = Socket::from(stream);
        assert_eq!(socket.tcp_user_timeout().unwrap(), Some(TEST_TIMEOUT));
    }

    #[test]
    fn connects_over_ipv6() {
        // Some build machines have no IPv6 loopback. That is not a failure of
        // this code, so the test has nothing to check there.
        let Ok(listener) = TcpListener::bind("[::1]:0") else {
            return;
        };
        let stream = connect_from_any_port(listener.local_addr().unwrap()).unwrap();
        assert!(stream.peer_addr().unwrap().is_ipv6());
    }

    #[test]
    fn reports_the_address_when_the_connection_is_refused() {
        // Bind a port and close it again, so that nothing listens there.
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let error = connect_from_any_port(address).unwrap_err();
        assert_eq!(error.address, address);
        assert_eq!(error.step, ConnectStep::Connect);
        assert_eq!(error.source.kind(), io::ErrorKind::ConnectionRefused);
        assert!(error.to_string().contains(&address.to_string()));
    }

    #[test]
    fn a_reserved_source_port_is_below_1024_or_refused_with_advice() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        // Which branch runs depends on who runs the tests: root may bind a
        // reserved port, and an ordinary user may not.
        match connect(address, TEST_TIMEOUT, SourcePort::Reserved) {
            Ok(stream) => {
                let source_port = stream.local_addr().unwrap().port();
                assert!(
                    (LOWEST_RESERVED_SOURCE_PORT..=HIGHEST_RESERVED_PORT).contains(&source_port),
                    "connected from port {source_port}"
                );
            }
            Err(error) => {
                assert_eq!(error.step, ConnectStep::PrepareSocket);
                assert_eq!(error.source.kind(), io::ErrorKind::PermissionDenied);
                assert!(error.to_string().contains("CAP_NET_BIND_SERVICE"));
            }
        }
    }
}
