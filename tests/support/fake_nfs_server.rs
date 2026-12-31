//! A fake NFS server for the end-to-end tests.
//!
//! It listens on a loopback port and answers the few procedures nfspulse
//! calls. A test chooses how long each procedure takes, and afterwards reads
//! the log of the calls that arrived.
//!
//! The one port serves all three RPC programs that nfspulse talks to: the
//! port mapper, the MOUNT service, and NFS. Every call names its program, so
//! they do not need a port each.
//!
//! Each connection is served by two threads. The reader decodes calls and
//! decides when each reply is due. The writer sends each reply when its time
//! has come. Because a reply's time depends only on its own call, a slow
//! procedure does not hold back a fast one, and replies leave in a different
//! order than their calls arrived, as they do on a real server.
//!
//! The server reuses nfspulse's XDR reader and writer, and its record
//! assembler for reading calls. What those do with bytes is checked against
//! the RFCs by the unit tests, so reusing them here does not hide an encoding
//! mistake.
//!
//! The server does not reuse nfspulse's constants for the numbers of
//! programs, procedures and statuses or for the limits on lengths. It states
//! each number itself, from the same RFCs. If both sides of a connection
//! took a number from one constant, a wrong number would agree with itself
//! and every test would still pass.

use std::fmt;
use std::io;
use std::io::{Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use nfspulse::rpc::RecordAssembler;
use nfspulse::xdr::{XdrError, XdrReader, XdrWriter};

/// RPC program number of the port mapper.
pub const PORTMAP_PROGRAM: u32 = 100_000;
/// RPC program number of the MOUNT service.
pub const MOUNT_PROGRAM: u32 = 100_005;
/// RPC program number of NFS.
pub const NFS_PROGRAM: u32 = 100_003;
/// Procedure number of port mapper GETPORT.
pub const PORTMAP_PROCEDURE_GETPORT: u32 = 3;
/// Procedure number of MOUNT MNT.
pub const MOUNT_PROCEDURE_MNT: u32 = 1;
/// Procedure number of MOUNT UMNT.
pub const MOUNT_PROCEDURE_UMNT: u32 = 3;
/// Procedure number of NFS NULL.
pub const NFS_PROCEDURE_NULL: u32 = 0;
/// Procedure number of NFS GETATTR.
pub const NFS_PROCEDURE_GETATTR: u32 = 1;
/// `auth_flavor` value of AUTH_NONE.
pub const AUTH_FLAVOR_NONE: u32 = 0;
/// `auth_flavor` value of AUTH_SYS.
pub const AUTH_FLAVOR_SYS: u32 = 1;

/// The one export the server has.
pub const EXPORT_PATH: &str = "/export";
/// The file handle of the export's root directory. Its length is not a
/// multiple of four, so that it travels with padding.
pub const ROOT_HANDLE: [u8; 10] = [0xfa, 0xce, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07];

// The numbers below, like the public ones above, are the server's own copies
// of numbers that nfspulse has constants for. The module documentation says
// why they are repeated. They come from RFC 1833 (the port mapper), RFC 5531
// (RPC and record marking) and RFC 1813 (MOUNT and NFS).
const PORTMAP_VERSION: u32 = 2;
const MOUNT_VERSION: u32 = 3;
const NFS_VERSION: u32 = 3;
const PROTOCOL_TCP: u32 = 6;
const RPC_VERSION: u32 = 2;
const MESSAGE_TYPE_CALL: u32 = 0;
const MESSAGE_TYPE_REPLY: u32 = 1;
const REPLY_STATUS_ACCEPTED: u32 = 0;
const ACCEPT_STATUS_SUCCESS: u32 = 0;
const ACCEPT_STATUS_PROCEDURE_UNAVAILABLE: u32 = 3;
const ACCEPT_STATUS_GARBAGE_ARGUMENTS: u32 = 4;
const MAX_AUTH_BODY_LENGTH: usize = 400;
const MAX_MACHINE_NAME_LENGTH: usize = 255;
const MAX_PATH_LENGTH: usize = 1024;
const MAX_FILE_HANDLE_SIZE: usize = 64;
const LAST_FRAGMENT_FLAG: u32 = 0x8000_0000;
const MOUNT_STATUS_OK: u32 = 0;
const MOUNT_STATUS_NO_SUCH_PATH: u32 = 2;
const NFS_STATUS_OK: u32 = 0;
const NFS_STATUS_BAD_HANDLE: u32 = 10_001;
const FILE_TYPE_DIRECTORY: u32 = 2;

/// The time that the export's root was last read, written and changed, in
/// seconds since the start of 1970. It is a moment in November 2023. Any
/// time would do, because nfspulse does not look at the attributes.
const ATTRIBUTE_TIME_SECONDS: u32 = 1_700_000_000;

/// Bytes asked of the socket in one read. A call from nfspulse is under 200
/// bytes, so one read nearly always returns whole calls.
const READ_BUFFER_SIZE: usize = 4096;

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
    /// Time the server waits before it answers a GETATTR call.
    pub getattr_delay: Duration,
    /// If set, GETATTR fails with this `nfsstat3` value.
    pub getattr_failure: Option<u32>,
    /// If set, MNT is refused with this `mountstat3` value.
    pub mount_refusal: Option<u32>,
    /// If true, the port mapper says that no MOUNT service is registered.
    pub mount_service_unregistered: bool,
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
    /// Who an AUTH_SYS credential says is calling. `None` for a credential
    /// of another flavor.
    pub identity: Option<UnixIdentity>,
    /// Which connection the call arrived on, counting accepted connections
    /// from zero.
    pub connection_index: usize,
}

/// The user and the group that an AUTH_SYS credential states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnixIdentity {
    /// The user id.
    pub uid: u32,
    /// The group id.
    pub gid: u32,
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
        Self::start_on(listener, behavior)
    }

    /// Starts a server on a socket that already listens.
    pub fn start_on(listener: TcpListener, behavior: Behavior) -> Self {
        let address = listener
            .local_addr()
            .expect("a bound socket has an address");
        let (call_log, calls) = mpsc::channel();
        let (accept_log, accepted_connections) = mpsc::channel();
        thread::spawn(move || {
            accept_connections(&listener, address.port(), &behavior, &call_log, &accept_log);
        });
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

    /// Waits until `count` more connections have been accepted, for at most
    /// `limit`. Returns how many were.
    ///
    /// The kernel completes a TCP handshake by itself, so a client can see
    /// its connection open a moment before the server gets to accept it. A
    /// test that has only just made a connection must therefore wait for it
    /// to show up here.
    pub fn wait_for_accepted_connections(&self, count: usize, limit: Duration) -> usize {
        let deadline = Instant::now() + limit;
        let mut accepted = 0;
        while accepted < count {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if self.accepted_connections.recv_timeout(remaining).is_err() {
                break;
            }
            accepted += 1;
        }
        accepted
    }
}

/// What the thread that reads one connection needs to know.
struct ConnectionContext {
    /// Which connection this is, counting accepted connections from zero.
    connection_index: usize,
    /// The port the server listens on, which is where the port mapper says
    /// the MOUNT service is.
    server_port: u16,
    behavior: Behavior,
    call_log: Sender<ReceivedCall>,
}

fn accept_connections(
    listener: &TcpListener,
    server_port: u16,
    behavior: &Behavior,
    call_log: &Sender<ReceivedCall>,
    accept_log: &Sender<Instant>,
) {
    for (connection_index, stream) in listener.incoming().enumerate() {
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
        let (scheduled_replies_sender, scheduled_replies) = mpsc::channel();
        let context = ConnectionContext {
            connection_index,
            server_port,
            behavior: behavior.clone(),
            call_log: call_log.clone(),
        };
        let fragment_replies = behavior.fragment_replies;
        thread::spawn(move || read_calls(stream, &context, &scheduled_replies_sender));
        thread::spawn(move || write_replies(writer_stream, &scheduled_replies, fragment_replies));
    }
}

/// A reply and the moment it may leave. The reader of a connection schedules
/// each reply, and the writer sends it when its time has come.
struct ScheduledReply {
    due: Instant,
    message: Vec<u8>,
    /// True if the server hangs up right after this reply.
    closes_connection: bool,
}

/// How many calls have arrived on one connection so far.
#[derive(Default)]
struct CallCounts {
    /// Calls of any kind. A test can have the connection closed after a
    /// number of them.
    all: u64,
    /// NFS NULL calls. A test can have every second one answered slowly.
    null: u64,
}

/// Reads calls until the client closes the connection or sends something
/// that is not a call. In the second case the server says why on standard
/// error and hangs up.
fn read_calls(
    mut stream: TcpStream,
    context: &ConnectionContext,
    scheduled_replies_sender: &Sender<ScheduledReply>,
) {
    let mut assembler = RecordAssembler::new();
    let mut buffer = [0u8; READ_BUFFER_SIZE];
    let mut counts = CallCounts::default();
    loop {
        let length = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return,
            Ok(length) => length,
        };
        let received_at = Instant::now();
        assembler.extend(&buffer[..length]);
        loop {
            let record = match assembler.next_record() {
                Ok(Some(record)) => record,
                Ok(None) => break,
                Err(error) => {
                    say_why_hanging_up(context, &error.to_string());
                    return;
                }
            };
            let call = match decode_call(&record) {
                Ok(call) => call,
                Err(error) => {
                    say_why_hanging_up(context, &error.to_string());
                    return;
                }
            };
            let reply = handle_call(&call, received_at, &mut counts, context);
            // The writer stops when the client is gone or the server has
            // hung up. Either way there is nobody left to read for.
            if scheduled_replies_sender.send(reply).is_err() {
                return;
            }
        }
    }
}

/// Says on standard error why the server gives up a connection.
///
/// The reading runs on a thread of the server, where a panic would not fail
/// the test that caused it. The test sees its connection close, and this
/// line says why.
fn say_why_hanging_up(context: &ConnectionContext, reason: &str) {
    eprintln!(
        "the fake NFS server closes connection {}: {reason}",
        context.connection_index
    );
}

/// Deals with one call: enters it in the log, counts it, and returns its
/// reply together with the moment the reply may leave.
fn handle_call(
    call: &Call,
    received_at: Instant,
    counts: &mut CallCounts,
    context: &ConnectionContext,
) -> ScheduledReply {
    log_call(call, received_at, context);
    counts.all += 1;
    if call.program == NFS_PROGRAM && call.procedure == NFS_PROCEDURE_NULL {
        counts.null += 1;
    }

    let behavior = &context.behavior;
    let delay = delay_for(call, behavior, counts.null);
    ScheduledReply {
        due: departure_time(received_at + delay, behavior.stall),
        message: build_reply(call, context),
        closes_connection: behavior.close_after_calls == Some(counts.all),
    }
}

/// Enters `call` in the log that the test reads.
fn log_call(call: &Call, received_at: Instant, context: &ConnectionContext) {
    let received = ReceivedCall {
        received_at,
        program: call.program,
        procedure: call.procedure,
        credential_flavor: call.credential_flavor,
        identity: call.identity,
        connection_index: context.connection_index,
    };
    // The test may have stopped listening to the log. The server keeps
    // serving regardless.
    let _ = context.call_log.send(received);
}

/// Returns how long the server sits on the reply to `call`.
/// `null_call_number` counts the NULL calls on this connection so far,
/// including this one.
fn delay_for(call: &Call, behavior: &Behavior, null_call_number: u64) -> Duration {
    match (call.program, call.version, call.procedure) {
        (NFS_PROGRAM, NFS_VERSION, NFS_PROCEDURE_NULL) => null_delay(behavior, null_call_number),
        (NFS_PROGRAM, NFS_VERSION, NFS_PROCEDURE_GETATTR) => behavior.getattr_delay,
        _ => Duration::ZERO,
    }
}

/// Returns the delay of the NULL call with the given number: the slow delay
/// for every second call if the test set one, and the ordinary delay
/// otherwise.
fn null_delay(behavior: &Behavior, null_call_number: u64) -> Duration {
    match behavior.slow_null_delay {
        Some(slow_delay) if null_call_number.is_multiple_of(2) => slow_delay,
        _ => behavior.null_delay,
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
struct Call<'record> {
    xid: u32,
    program: u32,
    version: u32,
    procedure: u32,
    credential_flavor: u32,
    identity: Option<UnixIdentity>,
    arguments: &'record [u8],
}

/// Why a record from a client is not a call that the server can answer.
#[derive(Debug)]
enum CallDecodeError {
    /// The record is not laid out as RFC 5531 describes a call.
    Malformed(XdrError),
    /// The message is not a call. A client must only send calls.
    NotACall { message_type: u32 },
    /// The client does not speak RPC version 2.
    WrongRpcVersion { rpc_version: u32 },
}

impl fmt::Display for CallDecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallDecodeError::Malformed(error) => write!(formatter, "malformed call: {error}"),
            CallDecodeError::NotACall { message_type } => write!(
                formatter,
                "a client must only send calls, but this message has type {message_type}"
            ),
            CallDecodeError::WrongRpcVersion { rpc_version } => write!(
                formatter,
                "a client must speak RPC version {RPC_VERSION}, but this call has version \
                 {rpc_version}"
            ),
        }
    }
}

impl From<XdrError> for CallDecodeError {
    fn from(error: XdrError) -> Self {
        CallDecodeError::Malformed(error)
    }
}

/// Decodes a call message (RFC 5531 section 9).
fn decode_call(record: &[u8]) -> Result<Call<'_>, CallDecodeError> {
    let mut reader = XdrReader::new(record);
    let xid = reader.read_u32()?;
    let message_type = reader.read_u32()?;
    if message_type != MESSAGE_TYPE_CALL {
        return Err(CallDecodeError::NotACall { message_type });
    }
    let rpc_version = reader.read_u32()?;
    if rpc_version != RPC_VERSION {
        return Err(CallDecodeError::WrongRpcVersion { rpc_version });
    }
    let program = reader.read_u32()?;
    let version = reader.read_u32()?;
    let procedure = reader.read_u32()?;
    let credential_flavor = reader.read_u32()?;
    let credential_body = reader.read_opaque(MAX_AUTH_BODY_LENGTH)?;
    let _verifier_flavor = reader.read_u32()?;
    let _verifier_body = reader.read_opaque(MAX_AUTH_BODY_LENGTH)?;
    let identity = if credential_flavor == AUTH_FLAVOR_SYS {
        Some(decode_identity(credential_body)?)
    } else {
        None
    };
    Ok(Call {
        xid,
        program,
        version,
        procedure,
        credential_flavor,
        identity,
        arguments: reader.remaining(),
    })
}

/// Decodes the user and the group from the body of an AUTH_SYS credential
/// (RFC 5531 appendix A).
fn decode_identity(credential_body: &[u8]) -> Result<UnixIdentity, XdrError> {
    let mut reader = XdrReader::new(credential_body);
    let _stamp = reader.read_u32()?;
    let _machine_name = reader.read_opaque(MAX_MACHINE_NAME_LENGTH)?;
    let uid = reader.read_u32()?;
    let gid = reader.read_u32()?;
    Ok(UnixIdentity { uid, gid })
}

/// Builds the reply message to `call`, without its record mark.
fn build_reply(call: &Call, context: &ConnectionContext) -> Vec<u8> {
    match results_for(call, context) {
        Some(Ok(results)) => encode_accepted_reply(call.xid, ACCEPT_STATUS_SUCCESS, &results),
        Some(Err(_)) => encode_accepted_reply(call.xid, ACCEPT_STATUS_GARBAGE_ARGUMENTS, &[]),
        None => encode_accepted_reply(call.xid, ACCEPT_STATUS_PROCEDURE_UNAVAILABLE, &[]),
    }
}

/// Carries out the procedure that `call` names and returns its XDR encoded
/// results. An error means that the arguments of the call could not be
/// decoded. `None` means that the server has no such procedure.
fn results_for(call: &Call, context: &ConnectionContext) -> Option<Result<Vec<u8>, XdrError>> {
    let behavior = &context.behavior;
    match (call.program, call.version, call.procedure) {
        (PORTMAP_PROGRAM, PORTMAP_VERSION, PORTMAP_PROCEDURE_GETPORT) => {
            Some(getport_results(call.arguments, context))
        }
        (MOUNT_PROGRAM, MOUNT_VERSION, MOUNT_PROCEDURE_MNT) => {
            Some(mnt_results(call.arguments, behavior))
        }
        // UMNT and NULL return nothing.
        (MOUNT_PROGRAM, MOUNT_VERSION, MOUNT_PROCEDURE_UMNT) => Some(Ok(Vec::new())),
        (NFS_PROGRAM, NFS_VERSION, NFS_PROCEDURE_NULL) => Some(Ok(Vec::new())),
        (NFS_PROGRAM, NFS_VERSION, NFS_PROCEDURE_GETATTR) => {
            Some(getattr_results(call.arguments, behavior))
        }
        _ => None,
    }
}

/// Answers GETPORT (RFC 1833 section 3): the port of the MOUNT service over
/// TCP is the server's own port, and nothing else is registered.
fn getport_results(arguments: &[u8], context: &ConnectionContext) -> Result<Vec<u8>, XdrError> {
    let mut reader = XdrReader::new(arguments);
    let program = reader.read_u32()?;
    let version = reader.read_u32()?;
    let protocol = reader.read_u32()?;
    let _port = reader.read_u32()?;
    reader.finish()?;

    let asks_for_mount =
        (program, version, protocol) == (MOUNT_PROGRAM, MOUNT_VERSION, PROTOCOL_TCP);
    let port = if asks_for_mount && !context.behavior.mount_service_unregistered {
        u32::from(context.server_port)
    } else {
        0
    };
    let mut results = XdrWriter::new();
    results.write_u32(port);
    Ok(results.into_bytes())
}

/// Answers MNT (RFC 1813 section 5.2.1) with the root handle of the one
/// export, or with a refusal.
fn mnt_results(arguments: &[u8], behavior: &Behavior) -> Result<Vec<u8>, XdrError> {
    let mut reader = XdrReader::new(arguments);
    let path = reader.read_opaque(MAX_PATH_LENGTH)?;
    reader.finish()?;

    let mut results = XdrWriter::new();
    if let Some(status) = behavior.mount_refusal {
        results.write_u32(status);
    } else if path != EXPORT_PATH.as_bytes() {
        results.write_u32(MOUNT_STATUS_NO_SUCH_PATH);
    } else {
        results.write_u32(MOUNT_STATUS_OK);
        results.write_opaque(&ROOT_HANDLE);
        // The list of accepted authentication flavors has one entry.
        results.write_u32(1);
        results.write_u32(AUTH_FLAVOR_SYS);
    }
    Ok(results.into_bytes())
}

/// Answers GETATTR (RFC 1813 section 3.3.1) with the attributes of a
/// directory if the handle is the export's root, or with a failure.
fn getattr_results(arguments: &[u8], behavior: &Behavior) -> Result<Vec<u8>, XdrError> {
    let mut reader = XdrReader::new(arguments);
    let handle = reader.read_opaque(MAX_FILE_HANDLE_SIZE)?;
    reader.finish()?;

    let mut results = XdrWriter::new();
    if let Some(status) = behavior.getattr_failure {
        results.write_u32(status);
    } else if handle != ROOT_HANDLE {
        results.write_u32(NFS_STATUS_BAD_HANDLE);
    } else {
        results.write_u32(NFS_STATUS_OK);
        write_directory_attributes(&mut results);
    }
    Ok(results.into_bytes())
}

/// Writes the `fattr3` of a directory (RFC 1813 section 2.6). The 64-bit
/// fields are written as two 32-bit halves, high half first.
fn write_directory_attributes(results: &mut XdrWriter) {
    results.write_u32(FILE_TYPE_DIRECTORY);
    results.write_u32(0o755); // mode
    results.write_u32(2); // nlink
    results.write_u32(0); // uid
    results.write_u32(0); // gid
    results.write_u32(0); // size, high half
    results.write_u32(4096); // size, low half
    results.write_u32(0); // used, high half
    results.write_u32(4096); // used, low half
    results.write_u32(0); // rdev.specdata1
    results.write_u32(0); // rdev.specdata2
    results.write_u32(0); // fsid, high half
    results.write_u32(1); // fsid, low half
    results.write_u32(0); // fileid, high half
    results.write_u32(2); // fileid, low half
    results.write_u32(ATTRIBUTE_TIME_SECONDS); // atime.seconds
    results.write_u32(0); // atime.nseconds
    results.write_u32(ATTRIBUTE_TIME_SECONDS); // mtime.seconds
    results.write_u32(0); // mtime.nseconds
    results.write_u32(ATTRIBUTE_TIME_SECONDS); // ctime.seconds
    results.write_u32(0); // ctime.nseconds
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

/// Sends each scheduled reply when it is due, until the reader stops or the
/// client is gone.
fn write_replies(
    mut stream: TcpStream,
    scheduled_replies: &Receiver<ScheduledReply>,
    fragment_replies: bool,
) {
    // The replies that the reader has scheduled and whose time has not come.
    let mut waiting: Vec<ScheduledReply> = Vec::new();
    loop {
        match wait_for_next(&waiting, scheduled_replies) {
            Wakeup::Scheduled(reply) => waiting.push(reply),
            Wakeup::Due => {}
            Wakeup::ReaderStopped => return,
        }
        for reply in take_due(&mut waiting, Instant::now()) {
            if write_record(&mut stream, &reply.message, fragment_replies).is_err() {
                return;
            }
            if reply.closes_connection {
                // The client may already have gone, which is just as good.
                let _ = stream.shutdown(Shutdown::Both);
                return;
            }
        }
    }
}

/// Why the writer of a connection has stopped waiting.
enum Wakeup {
    /// The reader has scheduled another reply.
    Scheduled(ScheduledReply),
    /// The earliest of the waiting replies is due.
    Due,
    /// The reader has stopped, so the connection is finished.
    ReaderStopped,
}

/// Waits until the reader schedules another reply or the earliest of the
/// `waiting` replies is due, whichever comes first.
fn wait_for_next(
    waiting: &[ScheduledReply],
    scheduled_replies: &Receiver<ScheduledReply>,
) -> Wakeup {
    let earliest_due = waiting.iter().map(|reply| reply.due).min();
    let Some(earliest_due) = earliest_due else {
        // Nothing is waiting, so only the reader can end the wait.
        return match scheduled_replies.recv() {
            Ok(reply) => Wakeup::Scheduled(reply),
            Err(_) => Wakeup::ReaderStopped,
        };
    };
    let time_left = earliest_due.saturating_duration_since(Instant::now());
    match scheduled_replies.recv_timeout(time_left) {
        Ok(reply) => Wakeup::Scheduled(reply),
        Err(RecvTimeoutError::Timeout) => Wakeup::Due,
        Err(RecvTimeoutError::Disconnected) => Wakeup::ReaderStopped,
    }
}

/// Takes the replies that are due at `now` out of `waiting` and returns
/// them, in the order in which the reader scheduled them.
fn take_due(waiting: &mut Vec<ScheduledReply>, now: Instant) -> Vec<ScheduledReply> {
    let mut due = Vec::new();
    let mut not_due_yet = Vec::new();
    for reply in waiting.drain(..) {
        if reply.due <= now {
            due.push(reply);
        } else {
            not_due_yet.push(reply);
        }
    }
    *waiting = not_due_yet;
    due
}

/// Writes one reply as a record (RFC 5531 section 11): in one piece, or
/// broken up if the test asked for fragmented replies.
fn write_record(stream: &mut TcpStream, message: &[u8], fragment_replies: bool) -> io::Result<()> {
    if fragment_replies {
        write_two_fragments(stream, message)
    } else {
        write_one_fragment(stream, message)
    }
}

/// Writes a reply as a single fragment, in one write.
fn write_one_fragment(stream: &mut TcpStream, message: &[u8]) -> io::Result<()> {
    let mut record = record_mark(message.len(), FragmentPosition::Last).to_vec();
    record.extend_from_slice(message);
    stream.write_all(&record)
}

/// Writes a reply as two fragments in three writes, the first of which ends
/// in the middle of a record mark.
fn write_two_fragments(stream: &mut TcpStream, message: &[u8]) -> io::Result<()> {
    // The first fragment carries five bytes, so that it ends in the middle of
    // an XDR item. Every reply is at least 24 bytes long.
    let (first, second) = message.split_at(5);
    let first_mark = record_mark(first.len(), FragmentPosition::NotLast);
    let second_mark = record_mark(second.len(), FragmentPosition::Last);
    stream.write_all(&first_mark[..2])?;
    stream.write_all(&[&first_mark[2..], first].concat())?;
    stream.write_all(&[&second_mark[..], second].concat())
}

/// Where a fragment stands in its record (RFC 5531 section 11).
enum FragmentPosition {
    /// Another fragment of the same record follows.
    NotLast,
    /// The record ends with this fragment.
    Last,
}

/// Builds the record mark of a fragment (RFC 5531 section 11): the length of
/// the fragment, with the top bit set if it is the last of its record.
fn record_mark(length: usize, position: FragmentPosition) -> [u8; 4] {
    let length = u32::try_from(length).expect("test replies are small");
    let mark = match position {
        FragmentPosition::NotLast => length,
        FragmentPosition::Last => length | LAST_FRAGMENT_FLAG,
    };
    mark.to_be_bytes()
}
