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

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::nfs3;

    const TEST_TIMEOUT: Duration = Duration::from_secs(5);

    /// Length in bytes of the record that carries a NULL call with an
    /// AUTH_NONE credential: a record mark and ten 32-bit words.
    const NULL_CALL_RECORD_LENGTH: usize = 44;

    /// Starts a server on a loopback port and returns its address. The
    /// server accepts one connection, reads one NULL call from it, and hands
    /// the XID of the call and the connection to `answer`.
    fn serve_one_call(answer: impl FnOnce([u8; 4], TcpStream) + Send + 'static) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _client_address) = listener.accept().unwrap();
            let mut call = [0u8; NULL_CALL_RECORD_LENGTH];
            stream.read_exact(&mut call).unwrap();
            // The XID follows the four bytes of the record mark.
            let xid = [call[4], call[5], call[6], call[7]];
            answer(xid, stream);
        });
        address
    }

    /// Makes one NULL call to the server at `address`.
    fn call_null(address: SocketAddr, timeout: Duration) -> Result<Vec<u8>, CallError> {
        let mut client = RpcClient::try_new(address, timeout, SourcePort::Ephemeral).unwrap();
        client.call(nfs3::NULL, &Credential::None, &[])
    }

    /// Returns the record of a reply to the call with the given XID, written
    /// out from RFC 5531 sections 9 and 11. `accept_status` is the low byte
    /// of `accept_stat`, and `results` follow it.
    fn reply_record(xid: [u8; 4], accept_status: u8, results: &[u8]) -> Vec<u8> {
        let mut message = Vec::new();
        message.extend_from_slice(&xid);
        message.extend_from_slice(&[0, 0, 0, 1]); // msg_type = REPLY
        message.extend_from_slice(&[0, 0, 0, 0]); // reply_stat = MSG_ACCEPTED
        message.extend_from_slice(&[0, 0, 0, 0]); // verf.flavor = AUTH_NONE
        message.extend_from_slice(&[0, 0, 0, 0]); // verf.body length = 0
        message.extend_from_slice(&[0, 0, 0, accept_status]);
        message.extend_from_slice(results);

        // The record mark: the flag of a last fragment and the length.
        let mark = 0x8000_0000 | message.len() as u32;
        let mut record = mark.to_be_bytes().to_vec();
        record.extend_from_slice(&message);
        record
    }

    #[test]
    fn returns_the_results_of_a_reply_that_arrives_in_two_pieces() {
        let address = serve_one_call(|xid, mut stream| {
            let record = reply_record(xid, 0, &[0xde, 0xad, 0xbe, 0xef]);
            // The first piece ends in the middle of the record mark.
            stream.write_all(&record[..2]).unwrap();
            thread::sleep(Duration::from_millis(20));
            stream.write_all(&record[2..]).unwrap();
        });
        let results = call_null(address, TEST_TIMEOUT).unwrap();
        assert_eq!(results, [0xde, 0xad, 0xbe, 0xef]);
    }

    #[test]
    fn skips_a_reply_to_another_call() {
        let address = serve_one_call(|xid, mut stream| {
            let other_xid = [xid[0], xid[1], xid[2], xid[3] ^ 0xff];
            let mut records = reply_record(other_xid, 0, &[1, 1, 1, 1]);
            records.extend(reply_record(xid, 0, &[2, 2, 2, 2]));
            stream.write_all(&records).unwrap();
        });
        let results = call_null(address, TEST_TIMEOUT).unwrap();
        assert_eq!(results, [2, 2, 2, 2]);
    }

    #[test]
    fn reports_a_call_that_the_server_refuses() {
        let address = serve_one_call(|xid, mut stream| {
            // accept_stat = PROG_UNAVAIL
            stream.write_all(&reply_record(xid, 1, &[])).unwrap();
        });
        let error = call_null(address, TEST_TIMEOUT).unwrap_err();
        assert!(
            matches!(error, CallError::Rejected(Rejection::ProgramUnavailable)),
            "{error:?}"
        );
    }

    #[test]
    fn reports_a_server_that_hangs_up_without_replying() {
        let address = serve_one_call(|_xid, stream| drop(stream));
        let error = call_null(address, TEST_TIMEOUT).unwrap_err();
        assert!(matches!(error, CallError::ConnectionClosed), "{error:?}");
    }

    #[test]
    fn gives_up_when_no_reply_arrives_within_the_timeout() {
        let timeout = Duration::from_millis(100);
        // The server keeps the connection open and silent until the test is
        // over, which it learns when `end_of_test` is dropped.
        let (end_of_test, wait_for_end_of_test) = mpsc::channel::<()>();
        let address = serve_one_call(move |_xid, stream| {
            let _ = wait_for_end_of_test.recv();
            drop(stream);
        });

        let started = Instant::now();
        let error = call_null(address, timeout).unwrap_err();
        // A wait cannot end early, so this bound is exact.
        assert!(started.elapsed() >= timeout);
        assert!(
            matches!(error, CallError::TimedOut { timeout: reported } if reported == timeout),
            "{error:?}"
        );
        drop(end_of_test);
    }
}
