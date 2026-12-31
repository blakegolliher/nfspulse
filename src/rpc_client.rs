//! A blocking RPC client that makes one call at a time.
//!
//! This is the simple way to talk RPC: send a call, then wait for its reply.
//! It is used where timing does not matter, which is the setup traffic before
//! probing starts. The latency probes do not use it, because waiting for each
//! reply would hide a stalled server; see `schedule` for why.

use std::error::Error;
use std::fmt;
use std::io;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

use crate::connection;
use crate::connection::{ConnectError, SourcePort};
use crate::rpc;
use crate::rpc::{Credential, Procedure, RecordAssembler, Rejection, RpcError, Xid, XidSequence};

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
        let xid = self.xids.allocate();
        let request = rpc::encode_call(xid, procedure, credential, arguments);
        let deadline = Instant::now() + self.timeout;

        self.send_call(&request)?;
        // The reply may arrive in several pieces, and behind replies to
        // earlier calls, so looking for it and reading more take turns until
        // it is there or the deadline has passed.
        loop {
            if let Some(results) = self.take_matching_reply(xid)? {
                return Ok(results);
            }
            self.read_more(deadline)?;
        }
    }

    /// Writes one encoded call to the connection.
    fn send_call(&mut self, request: &[u8]) -> Result<(), CallError> {
        // A server that has stopped reading must not block the write for
        // ever. The timeout is set here and not once in `try_new`, so that a
        // failure to set it is reported like any other failure of the call.
        // `try_new` can only return a `ConnectError`, which is about opening
        // the connection.
        self.stream.set_write_timeout(Some(self.timeout))?;
        self.stream.write_all(request)?;
        Ok(())
    }

    /// Looks through the records received so far for the reply to the call
    /// with the given XID. Returns the results that the reply carries, or
    /// `None` if the reply has not arrived in full yet. A reply in which the
    /// server refuses the call is returned as [`CallError::Rejected`].
    fn take_matching_reply(&mut self, xid: Xid) -> Result<Option<Vec<u8>>, CallError> {
        while let Some(record) = self.assembler.next_record()? {
            let reply = rpc::decode_reply(&record)?;
            // A reply with another XID answers an earlier call that had
            // already timed out. It is of no use to anyone, so the search
            // goes on with the next record.
            if reply.xid != xid {
                continue;
            }
            return match reply.result {
                Ok(results) => Ok(Some(results.to_vec())),
                Err(rejection) => Err(CallError::Rejected(rejection)),
            };
        }
        Ok(None)
    }

    /// Waits for more bytes from the server, until `deadline` at the latest,
    /// and hands them to the assembler.
    fn read_more(&mut self, deadline: Instant) -> Result<(), CallError> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(CallError::TimedOut {
                timeout: self.timeout,
            });
        }
        self.stream.set_read_timeout(Some(remaining))?;

        let mut buffer = [0u8; READ_BUFFER_SIZE];
        match self.stream.read(&mut buffer) {
            Ok(0) => Err(CallError::ConnectionClosed),
            Ok(length) => {
                self.assembler.extend(&buffer[..length]);
                Ok(())
            }
            // A signal cut the read short before any byte arrived. The
            // caller comes back, and the deadline still holds.
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            // A socket read that runs into its timeout reports
            // `WouldBlock` on Linux and `TimedOut` elsewhere.
            Err(error)
                if error.kind() == io::ErrorKind::WouldBlock
                    || error.kind() == io::ErrorKind::TimedOut =>
            {
                Err(CallError::TimedOut {
                    timeout: self.timeout,
                })
            }
            Err(error) => Err(CallError::Io(error)),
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
