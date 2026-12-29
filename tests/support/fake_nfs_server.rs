//! A fake NFS server for the end-to-end tests.
//!
//! It listens on a loopback port and answers the few procedures nfspulse
//! calls. A test chooses how long each procedure takes, and afterwards reads
//! the log of the calls that arrived.
//!
//! Each connection is served by two threads. The reader decodes calls and
//! decides when each reply is due. The writer sends each reply when its time
//! has come. Because a reply's time depends only on its own call, a slow
//! procedure does not hold back a fast one, and replies leave in a different
//! order than their calls arrived, as they do on a real server.
//!
//! The server reuses nfspulse's XDR reader and writer. The byte layouts those
//! produce are checked against the RFCs by the unit tests, so reusing them
//! here does not hide an encoding mistake.

use std::io;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use nfspulse::rpc::RecordAssembler;
use nfspulse::xdr::{XdrError, XdrReader, XdrWriter};

/// RPC program number of NFS.
pub const NFS_PROGRAM: u32 = 100_003;
/// Procedure number of NFS NULL.
pub const NFS_PROCEDURE_NULL: u32 = 0;
/// `auth_flavor` value of AUTH_NONE.
pub const AUTH_FLAVOR_NONE: u32 = 0;

const NFS_VERSION: u32 = 3;
const RPC_VERSION: u32 = 2;
const MESSAGE_TYPE_CALL: u32 = 0;
const MESSAGE_TYPE_REPLY: u32 = 1;
const REPLY_STATUS_ACCEPTED: u32 = 0;
const ACCEPT_STATUS_SUCCESS: u32 = 0;
const ACCEPT_STATUS_PROGRAM_UNAVAILABLE: u32 = 1;
const ACCEPT_STATUS_PROCEDURE_UNAVAILABLE: u32 = 3;
const MAX_AUTH_BODY_LENGTH: usize = 400;
const LAST_FRAGMENT_FLAG: u32 = 0x8000_0000;

/// How the fake server behaves. `Behavior::default()` answers everything at
/// once.
#[derive(Debug, Clone, Default)]
pub struct Behavior {
    /// Time the server waits before it answers a NULL call.
    pub null_delay: Duration,
    /// If set, the second, fourth, sixth and so on NULL call of a connection
    /// is answered after this delay instead of `null_delay`. With a long
    /// delay, replies overtake each other.
    pub slow_null_delay: Option<Duration>,
    /// If set, no reply leaves the server during this window. Calls are
    /// still read as they arrive, and their replies go out when the window
    /// ends.
    pub stall: Option<Stall>,
    /// If set, the server closes each connection after it has answered this
    /// many calls.
    pub close_after_calls: Option<u64>,
    /// If true, every reply is sent as two record fragments in three separate
    /// writes, one of which ends in the middle of a record mark.
    pub fragment_replies: bool,
}

/// A window of time during which the server sends nothing.
#[derive(Debug, Clone, Copy)]
pub struct Stall {
    /// The first moment at which replies are held back.
    pub begins: Instant,
    /// The moment the held replies are released.
    pub ends: Instant,
}

/// One call as the server received it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceivedCall {
    /// When the last byte of the call was read.
    pub received_at: Instant,
    /// The RPC program that was called.
    pub program: u32,
    /// The procedure that was called.
    pub procedure: u32,
    /// The `auth_flavor` of the call's credential.
    pub credential_flavor: u32,
}

/// A running fake server. Its threads live until the test process exits.
pub struct FakeNfsServer {
    address: SocketAddr,
    calls: Receiver<ReceivedCall>,
    accepted_connections: Receiver<Instant>,
}

impl FakeNfsServer {
    /// Starts a server on a free port of 127.0.0.1.
    pub fn start(behavior: Behavior) -> Self {
        let any_port: SocketAddr = SocketAddr::from(([127, 0, 0, 1], 0));
        Self::start_at(any_port, behavior)
    }

    /// Starts a server on the given address. A port of zero means any free
    /// port.
    pub fn start_at(address: SocketAddr, behavior: Behavior) -> Self {
        let listener = TcpListener::bind(address).expect("the loopback address is free");
        let address = listener
            .local_addr()
            .expect("a bound socket has an address");
        let (call_log, calls) = mpsc::channel();
        let (accept_log, accepted_connections) = mpsc::channel();
        thread::spawn(move || accept_connections(&listener, &behavior, &call_log, &accept_log));
        Self {
            address,
            calls,
            accepted_connections,
        }
    }

    /// The address the server listens on.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Returns the calls received since the last time this was called.
    pub fn take_received_calls(&self) -> Vec<ReceivedCall> {
        self.calls.try_iter().collect()
    }

    /// Returns how many connections were accepted since the last time this
    /// was called. Every handshake probe is one connection.
    pub fn take_accepted_connection_count(&self) -> usize {
        self.accepted_connections.try_iter().count()
    }
}

fn accept_connections(
    listener: &TcpListener,
    behavior: &Behavior,
    call_log: &Sender<ReceivedCall>,
    accept_log: &Sender<Instant>,
) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            return;
        };
        // The test may have stopped listening to the logs. The server keeps
        // serving regardless.
        let _ = accept_log.send(Instant::now());
        // Real NFS servers disable Nagle's algorithm. With it enabled, a
        // reply could wait for the client to acknowledge the previous one,
        // and the tests would measure that wait.
        if stream.set_nodelay(true).is_err() {
            return;
        }
        let Ok(writer_stream) = stream.try_clone() else {
            return;
        };
        let (reply_queue, due_replies) = mpsc::channel();
        let reader_behavior = behavior.clone();
        let reader_log = call_log.clone();
        let fragment_replies = behavior.fragment_replies;
        thread::spawn(move || read_calls(stream, &reader_behavior, &reader_log, &reply_queue));
        thread::spawn(move || write_replies(writer_stream, &due_replies, fragment_replies));
    }
}

/// A reply and the moment it may leave.
struct PendingReply {
    due: Instant,
    message: Vec<u8>,
    /// True if the server hangs up right after this reply.
    closes_connection: bool,
}

/// Reads calls until the client closes the connection or sends something
/// that is not a call.
fn read_calls(
    mut stream: TcpStream,
    behavior: &Behavior,
    call_log: &Sender<ReceivedCall>,
    reply_queue: &Sender<PendingReply>,
) {
    use std::io::Read;

    let mut assembler = RecordAssembler::new();
    let mut buffer = [0u8; 4096];
    let mut calls_on_this_connection = 0u64;
    let mut null_calls_on_this_connection = 0u64;
    loop {
        let length = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(length) => length,
        };
        let received_at = Instant::now();
        assembler.extend(&buffer[..length]);
        while let Ok(Some(record)) = assembler.next_record() {
            let Ok(call) = decode_call(&record) else {
                return;
            };
            let _ = call_log.send(ReceivedCall {
                received_at,
                program: call.program,
                procedure: call.procedure,
                credential_flavor: call.credential_flavor,
            });
            calls_on_this_connection += 1;
            if call.program == NFS_PROGRAM && call.procedure == NFS_PROCEDURE_NULL {
                null_calls_on_this_connection += 1;
            }

            let answer = answer(&call, behavior, null_calls_on_this_connection);
            let pending = PendingReply {
                due: departure_time(received_at + answer.delay, behavior.stall),
                message: answer.message,
                closes_connection: behavior.close_after_calls == Some(calls_on_this_connection),
            };
            if reply_queue.send(pending).is_err() {
                return;
            }
        }
    }
}

/// Returns when a reply that is ready at `ready_at` may leave: at once, or at
/// the end of the stall if it would fall inside one.
fn departure_time(ready_at: Instant, stall: Option<Stall>) -> Instant {
    match stall {
        Some(stall) if ready_at >= stall.begins && ready_at < stall.ends => stall.ends,
        _ => ready_at,
    }
}

/// The fields of a call message that the server looks at.
struct Call {
    xid: u32,
    program: u32,
    version: u32,
    procedure: u32,
    credential_flavor: u32,
}

/// Decodes a call message (RFC 5531 section 9).
fn decode_call(record: &[u8]) -> Result<Call, XdrError> {
    let mut reader = XdrReader::new(record);
    let xid = reader.read_u32()?;
    let message_type = reader.read_u32()?;
    let rpc_version = reader.read_u32()?;
    assert_eq!(
        message_type, MESSAGE_TYPE_CALL,
        "a client must only send calls"
    );
    assert_eq!(
        rpc_version, RPC_VERSION,
        "a client must speak RPC version 2"
    );
    let program = reader.read_u32()?;
    let version = reader.read_u32()?;
    let procedure = reader.read_u32()?;
    let credential_flavor = reader.read_u32()?;
    let _credential_body = reader.read_opaque(MAX_AUTH_BODY_LENGTH)?;
    let _verifier_flavor = reader.read_u32()?;
    let _verifier_body = reader.read_opaque(MAX_AUTH_BODY_LENGTH)?;
    Ok(Call {
        xid,
        program,
        version,
        procedure,
        credential_flavor,
    })
}

/// A reply message and how long the server sits on it.
struct Answer {
    delay: Duration,
    message: Vec<u8>,
}

/// Builds the reply to `call`. `null_call_number` counts the NULL calls on
/// this connection so far, including this one.
fn answer(call: &Call, behavior: &Behavior, null_call_number: u64) -> Answer {
    if call.program != NFS_PROGRAM || call.version != NFS_VERSION {
        let message = encode_accepted_reply(call.xid, ACCEPT_STATUS_PROGRAM_UNAVAILABLE, &[]);
        return Answer {
            delay: Duration::ZERO,
            message,
        };
    }
    match call.procedure {
        NFS_PROCEDURE_NULL => {
            let delay = match behavior.slow_null_delay {
                Some(slow_delay) if null_call_number.is_multiple_of(2) => slow_delay,
                _ => behavior.null_delay,
            };
            Answer {
                delay,
                message: encode_accepted_reply(call.xid, ACCEPT_STATUS_SUCCESS, &[]),
            }
        }
        _ => Answer {
            delay: Duration::ZERO,
            message: encode_accepted_reply(call.xid, ACCEPT_STATUS_PROCEDURE_UNAVAILABLE, &[]),
        },
    }
}

/// Encodes an accepted reply (RFC 5531 section 9) without its record mark.
fn encode_accepted_reply(xid: u32, accept_status: u32, results: &[u8]) -> Vec<u8> {
    let mut message = XdrWriter::new();
    message.write_u32(xid);
    message.write_u32(MESSAGE_TYPE_REPLY);
    message.write_u32(REPLY_STATUS_ACCEPTED);
    message.write_u32(AUTH_FLAVOR_NONE);
    message.write_opaque(&[]);
    message.write_u32(accept_status);
    message.write_encoded(results);
    message.into_bytes()
}

/// Sends each queued reply when it is due, until the reader hangs up or the
/// client is gone.
fn write_replies(
    mut stream: TcpStream,
    due_replies: &Receiver<PendingReply>,
    fragment_replies: bool,
) {
    let mut pending: Vec<PendingReply> = Vec::new();
    loop {
        let now = Instant::now();
        let next_due = pending.iter().map(|reply| reply.due).min();
        let received = match next_due {
            Some(due) => due_replies.recv_timeout(due.saturating_duration_since(now)),
            None => due_replies
                .recv()
                .map_err(|_| RecvTimeoutError::Disconnected),
        };
        match received {
            Ok(reply) => pending.push(reply),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        let now = Instant::now();
        let mut still_pending = Vec::new();
        for reply in pending {
            if reply.due > now {
                still_pending.push(reply);
                continue;
            }
            if write_record(&mut stream, &reply.message, fragment_replies).is_err() {
                return;
            }
            if reply.closes_connection {
                // The client may already have gone, which is just as good.
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
        }
        pending = still_pending;
    }
}

/// Writes one reply as a record (RFC 5531 section 11).
fn write_record(stream: &mut TcpStream, message: &[u8], fragmented: bool) -> io::Result<()> {
    use std::io::Write;

    if !fragmented {
        let mut record = record_mark(message.len(), true).to_vec();
        record.extend_from_slice(message);
        return stream.write_all(&record);
    }

    // The first fragment carries five bytes, so that it ends in the middle of
    // an XDR item. Every reply is at least 24 bytes long.
    let (first, second) = message.split_at(5);
    let first_mark = record_mark(first.len(), false);
    let second_mark = record_mark(second.len(), true);
    stream.write_all(&first_mark[..2])?;
    stream.write_all(&[&first_mark[2..], first].concat())?;
    stream.write_all(&[&second_mark[..], second].concat())
}

fn record_mark(length: usize, is_last_fragment: bool) -> [u8; 4] {
    let mut mark = u32::try_from(length).expect("test replies are small");
    if is_last_fragment {
        mark |= LAST_FRAGMENT_FLAG;
    }
    mark.to_be_bytes()
}
