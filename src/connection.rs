//! Opening TCP connections to a server.
//!
//! Every RPC connection nfspulse makes is opened here, so that all of them
//! share the socket options that the measurements depend on.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use socket2::{Domain, Protocol, SockAddr, Socket, Type};

/// Opens a TCP connection to `address` for RPC traffic.
///
/// `timeout` bounds both the connection attempt and, afterwards, how long sent
/// data may stay unacknowledged before the kernel gives the connection up.
///
/// # Errors
///
/// Returns a [`ConnectError`] if the socket cannot be created or configured,
/// or if the server does not accept the connection within `timeout`.
pub fn connect(address: SocketAddr, timeout: Duration) -> Result<TcpStream, ConnectError> {
    open(address, timeout).map_err(|source| ConnectError { address, source })
}

fn open(address: SocketAddr, timeout: Duration) -> io::Result<TcpStream> {
    let socket = Socket::new(
        Domain::for_address(address),
        Type::STREAM,
        Some(Protocol::TCP),
    )?;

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

    socket.connect_timeout(&SockAddr::from(address), timeout)?;
    Ok(TcpStream::from(socket))
}

/// The error returned when a connection cannot be opened.
#[derive(Debug)]
pub struct ConnectError {
    /// The address that was being connected to.
    pub address: SocketAddr,
    /// What the operating system reported.
    pub source: io::Error,
}

impl fmt::Display for ConnectError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "cannot connect to {}: {}",
            self.address, self.source
        )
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

    #[test]
    fn connects_with_nagle_disabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = connect(listener.local_addr().unwrap(), TEST_TIMEOUT).unwrap();
        assert!(
            stream.nodelay().unwrap(),
            "TCP_NODELAY must be set on every RPC connection"
        );
    }

    #[test]
    fn sets_the_user_timeout_to_the_probe_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = connect(listener.local_addr().unwrap(), TEST_TIMEOUT).unwrap();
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
        let stream = connect(listener.local_addr().unwrap(), TEST_TIMEOUT).unwrap();
        assert!(stream.peer_addr().unwrap().is_ipv6());
    }

    #[test]
    fn reports_the_address_when_the_connection_is_refused() {
        // Bind a port and close it again, so that nothing listens there.
        let address = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let error = connect(address, TEST_TIMEOUT).unwrap_err();
        assert_eq!(error.address, address);
        assert_eq!(error.source.kind(), io::ErrorKind::ConnectionRefused);
        assert!(error.to_string().contains(&address.to_string()));
    }
}
