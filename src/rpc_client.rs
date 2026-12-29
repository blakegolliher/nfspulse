//! A blocking RPC client that makes one call at a time.
//!
//! This is the simple way to talk RPC: send a call, then wait for its reply.
//! It is used where timing does not matter, which is the setup traffic before
//! probing starts. The latency probes do not use it, because waiting for each
//! reply would hide a stalled server; see `schedule` for why.

use std::error::Error;
use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::connection;
use crate::connection::{ConnectError, SourcePort};
use crate::rpc;
use crate::rpc::{Credential, Procedure, RecordAssembler, Rejection, RpcError, XidSequence};

/// Bytes asked of the socket in one read. Replies to setup calls are under
/// 200 bytes, so one read nearly always returns a whole reply.
const READ_BUFFER_SIZE: usize = 4096;

/// A connection to one RPC service that carries one call at a time.
#[derive(Debug)]
pub struct RpcClient {
    stream: TcpStream,
    assembler: RecordAssembler,
    xids: XidSequence,
    timeout: Duration,
}

impl RpcClient {
    /// Connects to the RPC service at `address`, from the kind of local port
    /// that `source_port` names. Each later call may take up to `timeout`,
    /// and so may the connection attempt.
    ///
    /// # Errors
    ///
    /// Returns a [`ConnectError`] if the connection cannot be opened.
    pub fn try_new(
        address: SocketAddr,
        timeout: Duration,
        source_port: SourcePort,
    ) -> Result<Self, ConnectError> {
        let stream = connection::connect(address, timeout, source_port)?;
        Ok(Self {
            stream,
            assembler: RecordAssembler::new(),
            xids: XidSequence::new(),
            timeout,
        })
    }

    /// Calls `procedure` and returns its XDR encoded results.
    ///
    /// # Errors
    ///
    /// Returns a [`CallError`] if the call cannot be sent, if no reply arrives
    /// within the timeout, if the reply is malformed, or if the server
    /// refuses to execute the call. After any error except
    /// [`CallError::Rejected`] the connection should be dropped.
    pub fn call(
        &mut self,
        procedure: Procedure,
        credential: &Credential,
        arguments: &[u8],
    ) -> Result<Vec<u8>, CallError> {
        use std::io::{Read, Write};

        let xid = self.xids.allocate();
        let request = rpc::encode_call(xid, procedure, credential, arguments);
        let deadline = Instant::now() + self.timeout;

        self.stream.set_write_timeout(Some(self.timeout))?;
        self.stream.write_all(&request)?;

        let mut buffer = [0u8; READ_BUFFER_SIZE];
        loop {
            while let Some(record) = self.assembler.next_record()? {
                let reply = rpc::decode_reply(&record)?;
                // A reply with another XID answers an earlier call that had
                // already timed out. It is of no use to anyone now.
                if reply.xid != xid {
                    continue;
                }
                return match reply.result {
                    Ok(results) => Ok(results.to_vec()),
                    Err(rejection) => Err(CallError::Rejected(rejection)),
                };
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(CallError::TimedOut {
                    timeout: self.timeout,
                });
            }
            self.stream.set_read_timeout(Some(remaining))?;
            match self.stream.read(&mut buffer) {
                Ok(0) => return Err(CallError::ConnectionClosed),
                Ok(length) => self.assembler.extend(&buffer[..length]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // A socket read that runs into its timeout reports
                // `WouldBlock` on Linux and `TimedOut` elsewhere.
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        || error.kind() == io::ErrorKind::TimedOut =>
                {
                    return Err(CallError::TimedOut {
                        timeout: self.timeout,
                    });
                }
                Err(error) => return Err(CallError::Io(error)),
            }
        }
    }
}

/// Why a call made through [`RpcClient`] produced no results.
#[derive(Debug)]
pub enum CallError {
    /// The socket reported an error.
    Io(io::Error),
    /// No reply arrived in time.
    TimedOut {
        /// How long the client waited.
        timeout: Duration,
    },
    /// The server closed the connection before replying.
    ConnectionClosed,
    /// The server sent something that is not a valid reply.
    Malformed(RpcError),
    /// The server understood the call and refused to execute it.
    Rejected(Rejection),
}

impl fmt::Display for CallError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Io(error) => write!(formatter, "the connection failed: {error}"),
            CallError::TimedOut { timeout } => write!(
                formatter,
                "no reply within {} ms; the server may be down, or a firewall may be dropping \
                 the traffic",
                timeout.as_millis()
            ),
            CallError::ConnectionClosed => write!(
                formatter,
                "the server closed the connection without replying; it may not accept requests \
                 from this client"
            ),
            CallError::Malformed(error) => write!(formatter, "{error}"),
            CallError::Rejected(rejection) => write!(formatter, "{rejection}"),
        }
    }
}

impl Error for CallError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            CallError::Io(error) => Some(error),
            CallError::Malformed(error) => Some(error),
            CallError::Rejected(rejection) => Some(rejection),
            CallError::TimedOut { .. } | CallError::ConnectionClosed => None,
        }
    }
}

impl From<io::Error> for CallError {
    fn from(error: io::Error) -> Self {
        CallError::Io(error)
    }
}

impl From<RpcError> for CallError {
    fn from(error: RpcError) -> Self {
        CallError::Malformed(error)
    }
}
