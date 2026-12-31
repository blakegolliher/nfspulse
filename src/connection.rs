//! Opening TCP connections to a server.
//!
//! Every RPC connection nfspulse makes is opened here, so that all of them
//! share the socket options that the measurements depend on.
//!
//! # Why a new connection leaves from a new port
//!
//! Every connection opened here has `TCP_USER_TIMEOUT` set, so the kernel
//! gives the connection up by itself once the server has acknowledged
//! nothing for the length of the probe timeout. The comment in
//! `Connector::prepare_socket` says why.
//!
//! When the kernel gives a connection up, it sends the server nothing. The
//! server may be alive all the same, with only the path between cut for a
//! few seconds, and then it still holds its end of the connection. A new
//! connection from the same local port to the same server has the same
//! addresses and ports as that old one. The server takes its first packet
//! for a stray packet of the old connection and does not accept it. The two
//! kernels need a second or more to sort this out, and all probes of that
//! time would be counted as lost although the server and the path were fine.
//!
//! The kernel avoids this by itself for the ports it picks. A reserved port
//! is picked here, and the search for a free one runs through the range in a
//! fixed order, so it would find the port of the connection that has just
//! failed again and again. A [`Connector`] therefore remembers the port it
//! used last and continues the search below it.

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

/// How many source ports `--reserved-port` has to choose from.
const RESERVED_SOURCE_PORT_COUNT: u16 = HIGHEST_RESERVED_PORT - LOWEST_RESERVED_SOURCE_PORT + 1;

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
/// This is for a caller that opens one connection to the address. A caller
/// that opens one after another uses a [`Connector`].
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
    Connector::new(address, timeout, source_port).connect()
}

/// Opens the TCP connections to one address, one after another, each from a
/// different source port than the one before. The module documentation
/// explains why that matters.
#[derive(Debug, Clone)]
pub struct Connector {
    address: SocketAddr,
    timeout: Duration,
    source_port: SourcePort,
    /// The reserved port that the latest connection was made from, or tried
    /// from. `None` until a reserved port has been used.
    latest_reserved_port: Option<u16>,
}

impl Connector {
    /// Creates a connector for RPC connections to `address`.
    ///
    /// `timeout` bounds each connection attempt and, afterwards, how long
    /// sent data may stay unacknowledged before the kernel gives the
    /// connection up.
    pub fn new(address: SocketAddr, timeout: Duration, source_port: SourcePort) -> Self {
        Self {
            address,
            timeout,
            source_port,
            latest_reserved_port: None,
        }
    }

    /// Tells the connector about a connection to the same address that was
    /// opened without it, so that the next connection does not leave from
    /// that connection's source port.
    pub fn avoid_source_port_of(&mut self, stream: &TcpStream) {
        if self.source_port != SourcePort::Reserved {
            return;
        }
        // A stream that cannot name its own address is broken in some way.
        // Then there is nothing to remember, and no harm in that.
        if let Ok(local_address) = stream.local_addr() {
            self.latest_reserved_port = Some(local_address.port());
        }
    }

    /// Opens a connection.
    ///
    /// # Errors
    ///
    /// Returns a [`ConnectError`] if the socket cannot be created or
    /// configured, if no reserved source port can be had when one is asked
    /// for, or if the server does not accept the connection in time.
    pub fn connect(&mut self) -> Result<TcpStream, ConnectError> {
        let address = self.address;
        let socket = self.prepare_socket().map_err(|cause| ConnectError {
            address,
            step: ConnectStep::PrepareSocket,
            cause,
        })?;
        socket
            .connect_timeout(&SockAddr::from(address), self.timeout)
            .map_err(|error| ConnectError {
                address,
                step: ConnectStep::Connect,
                cause: ConnectFailure::Io(error),
            })?;
        Ok(TcpStream::from(socket))
    }

    /// Creates the socket for a connection, binds it to a reserved source
    /// port if one was asked for, and sets its options.
    ///
    /// The port it binds becomes `latest_reserved_port`, so that the next
    /// connection leaves from a different one.
    fn prepare_socket(&mut self) -> Result<Socket, ConnectFailure> {
        let socket = Socket::new(
            Domain::for_address(self.address),
            Type::STREAM,
            Some(Protocol::TCP),
        )?;
        if self.source_port == SourcePort::Reserved {
            let port = bind_reserved_port(&socket, self.address, self.latest_reserved_port)?;
            // The port is remembered even if the server then does not
            // answer. An attempt that failed may have left traces on the
            // server as well.
            self.latest_reserved_port = Some(port);
        }

        // Without TCP_NODELAY the kernel may hold a small request back until
        // the previous one is acknowledged (Nagle's algorithm). Probes are
        // small and overlap, so that wait would be measured as server
        // latency.
        socket.set_tcp_nodelay(true)?;

        // If the server vanishes without closing the connection, the kernel
        // keeps retransmitting with a delay that doubles up to two minutes,
        // and reports nothing to the application for a quarter of an hour.
        // Once the server is back, the connection would stay stuck until the
        // next retransmission, and the display would blame the server for
        // the client's own backoff. TCP_USER_TIMEOUT makes the kernel fail
        // the connection after `timeout` without an acknowledgement, so the
        // prober can reconnect at once. A server that acknowledges but
        // answers slowly is not affected.
        socket.set_tcp_user_timeout(Some(self.timeout))?;
        Ok(socket)
    }
}

/// Binds `socket` to a free port from [`LOWEST_RESERVED_SOURCE_PORT`] to
/// [`HIGHEST_RESERVED_PORT`], on the wildcard address of the family that
/// `server` belongs to, and returns the port.
///
/// The search starts below `latest_port`, the port used last, and comes back
/// to that port only if every other one is taken.
fn bind_reserved_port(
    socket: &Socket,
    server: SocketAddr,
    latest_port: Option<u16>,
) -> Result<u16, ConnectFailure> {
    let any_address = match server {
        SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
    };
    // The kernel only picks a port by itself from the range above 1023, so
    // the candidates are tried one by one, from the top down.
    let mut port = match latest_port {
        Some(latest_port) => reserved_port_after(latest_port),
        None => HIGHEST_RESERVED_PORT,
    };
    for _ in 0..RESERVED_SOURCE_PORT_COUNT {
        let local_address = SockAddr::from(SocketAddr::new(any_address, port));
        match socket.bind(&local_address) {
            Ok(()) => return Ok(port),
            // Another socket has this port. The next one may be free.
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {}
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                return Err(ConnectFailure::ReservedPortDenied);
            }
            Err(error) => return Err(ConnectFailure::Io(error)),
        }
        port = reserved_port_after(port);
    }
    Err(ConnectFailure::NoReservedPortFree)
}

/// Returns the reserved port to try after `port`: the next one down, or the
/// highest again after the lowest.
fn reserved_port_after(port: u16) -> u16 {
    if port <= LOWEST_RESERVED_SOURCE_PORT || port > HIGHEST_RESERVED_PORT {
        HIGHEST_RESERVED_PORT
    } else {
        port - 1
    }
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

/// Why a step of opening a connection failed.
#[derive(Debug)]
pub enum ConnectFailure {
    /// The operating system reported an error.
    Io(io::Error),
    /// The operating system does not let this process use a source port
    /// below 1024. That takes root or `CAP_NET_BIND_SERVICE`.
    ReservedPortDenied,
    /// Every source port that `--reserved-port` chooses from is taken.
    NoReservedPortFree,
}

impl fmt::Display for ConnectFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConnectFailure::Io(error) => write!(formatter, "{error}"),
            ConnectFailure::ReservedPortDenied => write!(
                formatter,
                "a source port below 1024 needs root or the CAP_NET_BIND_SERVICE capability; \
                 run nfspulse with sudo, or drop --reserved-port"
            ),
            ConnectFailure::NoReservedPortFree => write!(
                formatter,
                "every source port from {LOWEST_RESERVED_SOURCE_PORT} to \
                 {HIGHEST_RESERVED_PORT} is in use; probe fewer endpoints at once, or drop \
                 --reserved-port"
            ),
        }
    }
}

impl From<io::Error> for ConnectFailure {
    fn from(error: io::Error) -> Self {
        ConnectFailure::Io(error)
    }
}

/// The error returned when a connection cannot be opened.
#[derive(Debug)]
pub struct ConnectError {
    /// The address that was being connected to.
    pub address: SocketAddr,
    /// The step that failed.
    pub step: ConnectStep,
    /// Why it failed.
    pub cause: ConnectFailure,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.step {
            ConnectStep::PrepareSocket => write!(
                formatter,
                "cannot set up a socket to reach {}: {}",
                self.address, self.cause
            ),
            ConnectStep::Connect => write!(
                formatter,
                "cannot connect to {}: {}",
                self.address, self.cause
            ),
        }
    }
}

impl Error for ConnectError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.cause {
            ConnectFailure::Io(error) => Some(error),
            ConnectFailure::ReservedPortDenied | ConnectFailure::NoReservedPortFree => None,
        }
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
        let ConnectFailure::Io(os_error) = &error.cause else {
            panic!("a refused connection is reported by the operating system: {error}");
        };
        assert_eq!(os_error.kind(), io::ErrorKind::ConnectionRefused);
        assert!(error.to_string().contains(&address.to_string()));
    }

    #[test]
    fn the_search_for_a_reserved_port_goes_down_and_starts_again_at_the_top() {
        assert_eq!(reserved_port_after(1023), 1022);
        assert_eq!(reserved_port_after(513), 512);
        assert_eq!(reserved_port_after(512), 1023);
    }

    #[test]
    fn the_search_for_a_reserved_port_ends_at_the_port_used_last() {
        // Starting below port 700, the search must reach every port of the
        // range once, and port 700 itself at the very end.
        let mut port = reserved_port_after(700);
        let mut visited = vec![port];
        for _ in 1..RESERVED_SOURCE_PORT_COUNT {
            port = reserved_port_after(port);
            visited.push(port);
        }
        // The ports from 512 to 1023 are the candidates.
        let port_count = usize::from(RESERVED_SOURCE_PORT_COUNT);
        assert_eq!(port_count, 1023 - 512 + 1);
        assert_eq!(visited.len(), port_count);
        assert_eq!(visited.first(), Some(&699));
        assert_eq!(visited.last(), Some(&700));
        visited.sort_unstable();
        visited.dedup();
        assert_eq!(visited.len(), port_count, "a port was visited twice");
    }

    #[test]
    fn a_port_outside_the_range_sends_the_search_to_the_top() {
        // A connection made from a port the kernel picked says nothing
        // about where to look for a reserved one.
        assert_eq!(reserved_port_after(40_000), 1023);
        assert_eq!(reserved_port_after(80), 1023);
    }

    /// Returns the connection of an attempt from a reserved port, or `None`
    /// if the attempt failed because the tests run as a user who may not use
    /// such a port. Only root may, so for an ordinary user a test of reserved
    /// ports has nothing more to check; the advice in the error has its own
    /// test.
    ///
    /// Any other failure is a failed test. Without this check, a mistake in
    /// the binding would pass unseen even for root.
    fn unless_reserved_ports_are_denied(
        attempt: Result<TcpStream, ConnectError>,
    ) -> Option<TcpStream> {
        match attempt {
            Ok(stream) => Some(stream),
            Err(error) => {
                assert!(
                    matches!(error.cause, ConnectFailure::ReservedPortDenied),
                    "{error}"
                );
                None
            }
        }
    }

    #[test]
    fn a_connector_makes_each_connection_from_a_new_reserved_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let mut connector = Connector::new(address, TEST_TIMEOUT, SourcePort::Reserved);
        let Some(first) = unless_reserved_ports_are_denied(connector.connect()) else {
            return;
        };
        let first_port = first.local_addr().unwrap().port();
        // The first connection is closed, as a failed one would be, so its
        // port is free again and a search from the top would find it.
        drop(first);
        let second = connector.connect().unwrap();
        let second_port = second.local_addr().unwrap().port();
        assert_ne!(second_port, first_port);
        assert!((LOWEST_RESERVED_SOURCE_PORT..=HIGHEST_RESERVED_PORT).contains(&second_port));
    }

    #[test]
    fn a_connector_avoids_the_port_of_a_connection_it_is_told_about() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let first_attempt = connect(address, TEST_TIMEOUT, SourcePort::Reserved);
        let Some(first) = unless_reserved_ports_are_denied(first_attempt) else {
            return;
        };
        let first_port = first.local_addr().unwrap().port();
        let mut connector = Connector::new(address, TEST_TIMEOUT, SourcePort::Reserved);
        connector.avoid_source_port_of(&first);
        drop(first);
        let second = connector.connect().unwrap();
        assert_ne!(second.local_addr().unwrap().port(), first_port);
    }

    #[test]
    fn a_range_without_a_free_reserved_port_is_reported_with_advice() {
        // Taking all 512 ports to provoke the error would disturb whatever
        // else runs on the machine, so the error is built by hand.
        let error = ConnectError {
            address: SocketAddr::from(([192, 0, 2, 1], 2049)),
            step: ConnectStep::PrepareSocket,
            cause: ConnectFailure::NoReservedPortFree,
        };
        let message = error.to_string();
        assert!(message.contains("192.0.2.1:2049"), "{message}");
        assert!(message.contains("from 512 to 1023"), "{message}");
        assert!(message.contains("--reserved-port"), "{message}");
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
                assert!(
                    matches!(error.cause, ConnectFailure::ReservedPortDenied),
                    "{error}"
                );
                assert!(error.to_string().contains("CAP_NET_BIND_SERVICE"));
            }
        }
    }
}
