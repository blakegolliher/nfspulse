//! ONC RPC version 2 messages and TCP record marking, from RFC 5531.
//!
//! nfspulse is always the client, so this module encodes call messages and
//! decodes reply messages, and nothing else. It never touches a socket. The
//! modules for each protocol (`portmap`, `mount`, `nfs3`) supply the procedure numbers and
//! the XDR encoded arguments, and decode the results that this module hands
//! back.
//!
//! Over TCP, RPC messages are sent as records (RFC 5531 section 11). A record
//! is one or more fragments, and each fragment starts with a four-byte mark
//! holding its length and a flag that says whether it is the last one.
//! [`encode_call`] produces a complete single-fragment record, and
//! [`RecordAssembler`] rebuilds records from whatever pieces the network
//! delivers.

use std::error::Error;
use std::fmt;
use std::mem;
use std::process;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::xdr::{XdrError, XdrReader, XdrWriter};

/// The version of the RPC protocol itself (RFC 5531 section 9, `rpcvers`).
const RPC_VERSION: u32 = 2;

/// `msg_type` value of a call (RFC 5531 section 9).
const MESSAGE_TYPE_CALL: u32 = 0;
/// `msg_type` value of a reply (RFC 5531 section 9).
const MESSAGE_TYPE_REPLY: u32 = 1;

/// `reply_stat` value `MSG_ACCEPTED` (RFC 5531 section 9).
const REPLY_STATUS_ACCEPTED: u32 = 0;
/// `reply_stat` value `MSG_DENIED` (RFC 5531 section 9).
const REPLY_STATUS_DENIED: u32 = 1;

/// `accept_stat` value `SUCCESS` (RFC 5531 section 9).
const ACCEPT_STATUS_SUCCESS: u32 = 0;
/// `accept_stat` value `PROG_UNAVAIL` (RFC 5531 section 9).
const ACCEPT_STATUS_PROGRAM_UNAVAILABLE: u32 = 1;
/// `accept_stat` value `PROG_MISMATCH` (RFC 5531 section 9).
const ACCEPT_STATUS_PROGRAM_MISMATCH: u32 = 2;
/// `accept_stat` value `PROC_UNAVAIL` (RFC 5531 section 9).
const ACCEPT_STATUS_PROCEDURE_UNAVAILABLE: u32 = 3;
/// `accept_stat` value `GARBAGE_ARGS` (RFC 5531 section 9).
const ACCEPT_STATUS_GARBAGE_ARGUMENTS: u32 = 4;
/// `accept_stat` value `SYSTEM_ERR` (RFC 5531 section 9).
const ACCEPT_STATUS_SYSTEM_ERROR: u32 = 5;

/// `reject_stat` value `RPC_MISMATCH` (RFC 5531 section 9).
const REJECT_STATUS_RPC_MISMATCH: u32 = 0;
/// `reject_stat` value `AUTH_ERROR` (RFC 5531 section 9).
const REJECT_STATUS_AUTHENTICATION_ERROR: u32 = 1;

/// `auth_flavor` value `AUTH_NONE` (RFC 5531 section 8.2).
const AUTH_FLAVOR_NONE: u32 = 0;
/// `auth_flavor` value `AUTH_SYS` (RFC 5531 section 8.2).
const AUTH_FLAVOR_SYS: u32 = 1;

/// `auth_stat` value `AUTH_BADCRED` (RFC 5531 section 9).
const AUTH_STATUS_BAD_CREDENTIAL: u32 = 1;
/// `auth_stat` value `AUTH_REJECTEDCRED` (RFC 5531 section 9).
const AUTH_STATUS_REJECTED_CREDENTIAL: u32 = 2;
/// `auth_stat` value `AUTH_BADVERF` (RFC 5531 section 9).
const AUTH_STATUS_BAD_VERIFIER: u32 = 3;
/// `auth_stat` value `AUTH_REJECTEDVERF` (RFC 5531 section 9).
const AUTH_STATUS_REJECTED_VERIFIER: u32 = 4;
/// `auth_stat` value `AUTH_TOOWEAK` (RFC 5531 section 9). It is one of the
/// values that a server may send when a request comes from a source port of
/// 1024 or above; see [`Rejection::may_need_reserved_port`].
const AUTH_STATUS_TOO_WEAK: u32 = 5;

/// Largest body of an `opaque_auth` in bytes (RFC 5531 section 8.2).
const MAX_AUTH_BODY_LENGTH: usize = 400;

/// Largest `machinename` of an AUTH_SYS credential in bytes (RFC 5531
/// appendix A).
const MAX_MACHINE_NAME_LENGTH: usize = 255;

/// Bit of a record mark that is set on the last fragment of a record (RFC 5531
/// section 11). The other 31 bits hold the fragment length.
const LAST_FRAGMENT_FLAG: u32 = 0x8000_0000;

/// Largest fragment in bytes: the largest number that the 31 length bits of
/// a record mark can hold (RFC 5531 section 11).
const MAX_FRAGMENT_LENGTH: usize = 0x7fff_ffff;

/// Size in bytes of a record mark (RFC 5531 section 11).
const RECORD_MARK_SIZE: usize = 4;

/// Largest record in bytes that nfspulse accepts from a server.
///
/// The largest reply nfspulse ever asks for is a MOUNT reply of under 200
/// bytes, so 64 KiB leaves ample room while bounding the memory that a broken
/// or hostile server can make the client hold.
pub const MAX_RECORD_SIZE: usize = 64 * 1024;

/// The transaction identifier of a call (RFC 5531 section 9). The server
/// copies it into the reply, which is how a reply is matched to its call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Xid(pub u32);

impl fmt::Display for Xid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:#010x}", self.0)
    }
}

/// Hands out the transaction identifiers for the calls of one client.
#[derive(Debug)]
pub struct XidSequence {
    next: u32,
}

impl XidSequence {
    /// Creates a sequence that starts at a value derived from the clock and
    /// the process identifier.
    ///
    /// Servers keep a cache of recent replies, keyed by XID and client
    /// address, to answer retransmitted calls. Starting every run at the same
    /// XID could match an entry left by an earlier run that used the same
    /// source port, which `--reserved-port` makes likely.
    pub fn new() -> Self {
        Self {
            next: start_from_clock_and_process(),
        }
    }

    /// Returns an identifier that this sequence has not returned before, short
    /// of four billion calls.
    pub fn allocate(&mut self) -> Xid {
        let xid = Xid(self.next);
        self.next = self.next.wrapping_add(1);
        xid
    }
}

impl Default for XidSequence {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns a number that is unlikely to repeat from one run of nfspulse to
/// the next, for [`XidSequence::new`] to start at.
///
/// The number only has to differ. Nobody has to be kept from guessing it, so
/// it is three numbers that are at hand, combined with XOR.
fn start_from_clock_and_process() -> u32 {
    // The wall clock is read here only for a number that differs between
    // runs. It is never part of a latency. A clock set to before 1970 counts
    // as zero, and the process identifier still varies the result.
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();

    // The nanoseconds differ between two runs that start within the same
    // second.
    let nanoseconds = since_epoch.subsec_nanos();

    // The seconds differ between two runs that are far apart, whose
    // nanoseconds could happen to be the same. The cast keeps the low 32
    // bits on purpose: the bits above them change once in 136 years.
    let seconds = since_epoch.as_secs() as u32;

    // The process identifier differs between two runs that start at the same
    // moment, for example from a script that starts one for each server.
    // Process identifiers are small numbers, and the nanoseconds stay below
    // 2^30, so the identifier is rotated by half a word to make the upper
    // bits of the result vary as well.
    let process_bits = process::id().rotate_left(16);

    nanoseconds ^ seconds ^ process_bits
}

/// The address of one remote procedure: a program, a version of that program,
/// and a procedure within it (RFC 5531 section 9, `prog`, `vers`, `proc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Procedure {
    /// The RPC program number, such as 100003 for NFS.
    pub program: u32,
    /// The version of the program.
    pub version: u32,
    /// The procedure number within that version.
    pub number: u32,
}

/// The AUTH_SYS credential body (RFC 5531 appendix A, `authsys_parms`), which
/// tells the server which Unix user is calling.
///
/// nfspulse never sends supplementary groups: the export's root directory is
/// readable without them on any server worth probing, and leaving them out
/// keeps every request the same size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthSys {
    stamp: u32,
    machine_name: String,
    uid: u32,
    gid: u32,
}

impl AuthSys {
    /// Creates a credential for the given user.
    ///
    /// `stamp` is an arbitrary number chosen by the client. `machine_name` is
    /// the client's host name; servers only log it.
    ///
    /// # Errors
    ///
    /// Returns [`MachineNameTooLong`] if `machine_name` exceeds the 255 bytes
    /// that the protocol allows.
    pub fn try_new(
        stamp: u32,
        machine_name: String,
        uid: u32,
        gid: u32,
    ) -> Result<Self, MachineNameTooLong> {
        if machine_name.len() > MAX_MACHINE_NAME_LENGTH {
            return Err(MachineNameTooLong {
                length: machine_name.len(),
            });
        }
        Ok(Self {
            stamp,
            machine_name,
            uid,
            gid,
        })
    }
}

/// The error returned by [`AuthSys::try_new`] for an oversized machine name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineNameTooLong {
    /// Length of the rejected name in bytes.
    pub length: usize,
}

impl fmt::Display for MachineNameTooLong {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the host name is {} bytes long, but an RPC credential can carry at most \
             {MAX_MACHINE_NAME_LENGTH}; shorten the host name",
            self.length
        )
    }
}

impl Error for MachineNameTooLong {}

/// The credential sent with a call (RFC 5531 section 8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    /// AUTH_NONE: the caller does not identify itself.
    None,
    /// AUTH_SYS: the caller states a Unix user and group.
    Sys(AuthSys),
}

/// Encodes a call message as one complete TCP record, ready to be written to
/// a socket.
///
/// `arguments` are the procedure's arguments, already XDR encoded.
///
/// # Panics
///
/// Panics if the message would not fit in one fragment, which is 2 GiB. No
/// caller can reach that: the largest call nfspulse sends carries a path of at
/// most 1024 bytes.
// RFC 5531 section 9: `rpc_msg` is `xid`, `msg_type`, then for a call the
// `call_body`: `rpcvers`, `prog`, `vers`, `proc`, `cred`, `verf`, and finally
// the procedure's arguments.
pub fn encode_call(
    xid: Xid,
    procedure: Procedure,
    credential: &Credential,
    arguments: &[u8],
) -> Vec<u8> {
    let mut message = XdrWriter::new();
    message.write_u32(xid.0);
    message.write_u32(MESSAGE_TYPE_CALL);
    message.write_u32(RPC_VERSION);
    message.write_u32(procedure.program);
    message.write_u32(procedure.version);
    message.write_u32(procedure.number);
    write_credential(&mut message, credential);
    // The verifier proves the credential is genuine. Neither AUTH_NONE nor
    // AUTH_SYS has anything to prove, so both use an empty AUTH_NONE verifier.
    message.write_u32(AUTH_FLAVOR_NONE);
    message.write_opaque(&[]);
    message.write_encoded(arguments);
    frame_as_single_fragment(&message.into_bytes())
}

// RFC 5531 section 8.2: `opaque_auth` is a flavor followed by an opaque body
// of at most 400 bytes. RFC 5531 appendix A: for AUTH_SYS the body is
// `authsys_parms`: `stamp`, `machinename<255>`, `uid`, `gid`, `gids<16>`.
fn write_credential(message: &mut XdrWriter, credential: &Credential) {
    match credential {
        Credential::None => {
            message.write_u32(AUTH_FLAVOR_NONE);
            message.write_opaque(&[]);
        }
        Credential::Sys(auth_sys) => {
            let mut body = XdrWriter::new();
            body.write_u32(auth_sys.stamp);
            body.write_string(&auth_sys.machine_name);
            body.write_u32(auth_sys.uid);
            body.write_u32(auth_sys.gid);
            // `gids` is a variable-length array, which starts with its element
            // count (RFC 4506 section 4.13). The count is zero.
            body.write_u32(0);
            message.write_u32(AUTH_FLAVOR_SYS);
            message.write_opaque(&body.into_bytes());
        }
    }
}

// RFC 5531 section 11: a fragment is a four-byte header followed by the
// fragment data. The header's top bit marks the last fragment and its low 31
// bits are the length of the data.
fn frame_as_single_fragment(message: &[u8]) -> Vec<u8> {
    assert!(
        message.len() <= MAX_FRAGMENT_LENGTH,
        "a call message is at most a few kilobytes, far below the 2 GiB fragment limit"
    );
    let length = u32::try_from(message.len())
        .expect("a length within the fragment limit takes 31 bits, so it fits in 32");
    let mut record = Vec::with_capacity(RECORD_MARK_SIZE + message.len());
    record.extend_from_slice(&(LAST_FRAGMENT_FLAG | length).to_be_bytes());
    record.extend_from_slice(message);
    record
}

/// A decoded reply message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply<'record> {
    /// The transaction identifier, copied by the server from the call.
    pub xid: Xid,
    /// The XDR encoded results of the procedure if the server executed it, or
    /// the reason it refused to.
    pub result: Result<&'record [u8], Rejection>,
}

/// Decodes one reply message. `record` is a whole record without its record
/// marks, as produced by [`RecordAssembler`].
///
/// # Errors
///
/// Returns an [`RpcError`] if the bytes are not a well-formed reply. A reply
/// in which the server refuses the call is well formed: it decodes to a
/// [`Reply`] whose `result` is a [`Rejection`].
// RFC 5531 section 9: `rpc_msg` is `xid`, `msg_type`, then for a reply the
// `reply_body`, a union on `reply_stat` of `accepted_reply` and
// `rejected_reply`.
pub fn decode_reply(record: &[u8]) -> Result<Reply<'_>, RpcError> {
    let mut reader = XdrReader::new(record);
    let xid = Xid(reader.read_u32()?);
    let message_type = reader.read_u32()?;
    if message_type != MESSAGE_TYPE_REPLY {
        return Err(RpcError::NotAReply { message_type });
    }
    // A reply that the server accepted can still say that the call was not
    // executed, so that decoder returns either the results or a rejection. A
    // denied reply is always a rejection.
    let result = match reader.read_u32()? {
        REPLY_STATUS_ACCEPTED => decode_accepted_reply(reader)?,
        REPLY_STATUS_DENIED => Err(decode_rejected_reply(reader)?),
        value => {
            return Err(RpcError::UnknownDiscriminant {
                field: "reply_stat",
                value,
            });
        }
    };
    Ok(Reply { xid, result })
}

/// Decodes the part of a reply that follows `MSG_ACCEPTED`.
///
/// The result has two layers. The outer one says whether the bytes are a
/// well-formed reply. The inner one becomes the `result` of the [`Reply`]:
/// the procedure's results if the server executed the call, or the reason it
/// did not.
// RFC 5531 section 9: `accepted_reply` is the server's verifier followed by a
// union on `accept_stat`. `SUCCESS` carries the procedure's results and
// `PROG_MISMATCH` carries the lowest and highest supported versions.
fn decode_accepted_reply<'record>(
    mut reader: XdrReader<'record>,
) -> Result<Result<&'record [u8], Rejection>, RpcError> {
    let _verifier_flavor = reader.read_u32()?;
    let _verifier_body = reader.read_opaque(MAX_AUTH_BODY_LENGTH)?;
    let accept_status = reader.read_u32()?;
    if accept_status == ACCEPT_STATUS_SUCCESS {
        // Everything after the status is the procedure's results, which only
        // the caller knows how to decode.
        return Ok(Ok(reader.remaining()));
    }
    let rejection = match accept_status {
        ACCEPT_STATUS_PROGRAM_UNAVAILABLE => Rejection::ProgramUnavailable,
        ACCEPT_STATUS_PROGRAM_MISMATCH => {
            let lowest = reader.read_u32()?;
            let highest = reader.read_u32()?;
            Rejection::ProgramMismatch { lowest, highest }
        }
        ACCEPT_STATUS_PROCEDURE_UNAVAILABLE => Rejection::ProcedureUnavailable,
        ACCEPT_STATUS_GARBAGE_ARGUMENTS => Rejection::GarbageArguments,
        ACCEPT_STATUS_SYSTEM_ERROR => Rejection::SystemError,
        value => {
            return Err(RpcError::UnknownDiscriminant {
                field: "accept_stat",
                value,
            });
        }
    };
    reader.finish()?;
    Ok(Err(rejection))
}

/// Decodes the part of a reply that follows `MSG_DENIED`.
// RFC 5531 section 9: `rejected_reply` is a union on `reject_stat`.
// `RPC_MISMATCH` carries the lowest and highest supported RPC versions and
// `AUTH_ERROR` carries an `auth_stat`.
fn decode_rejected_reply(mut reader: XdrReader<'_>) -> Result<Rejection, RpcError> {
    let rejection = match reader.read_u32()? {
        REJECT_STATUS_RPC_MISMATCH => {
            let lowest = reader.read_u32()?;
            let highest = reader.read_u32()?;
            Rejection::RpcVersionMismatch { lowest, highest }
        }
        REJECT_STATUS_AUTHENTICATION_ERROR => Rejection::AuthenticationError {
            status: reader.read_u32()?,
        },
        value => {
            return Err(RpcError::UnknownDiscriminant {
                field: "reject_stat",
                value,
            });
        }
    };
    reader.finish()?;
    Ok(rejection)
}

/// The reason a server gave for not executing a call (RFC 5531 section 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// `PROG_UNAVAIL`: the program is not offered on this port.
    ProgramUnavailable,
    /// `PROG_MISMATCH`: the program is offered, but not in this version.
    ProgramMismatch {
        /// Lowest version the server supports.
        lowest: u32,
        /// Highest version the server supports.
        highest: u32,
    },
    /// `PROC_UNAVAIL`: the program has no such procedure.
    ProcedureUnavailable,
    /// `GARBAGE_ARGS`: the server could not decode the arguments.
    GarbageArguments,
    /// `SYSTEM_ERR`: the server failed internally, for example for lack of
    /// memory.
    SystemError,
    /// `RPC_MISMATCH`: the server does not speak RPC version 2.
    RpcVersionMismatch {
        /// Lowest RPC version the server supports.
        lowest: u32,
        /// Highest RPC version the server supports.
        highest: u32,
    },
    /// `AUTH_ERROR`: the server refused the credential.
    AuthenticationError {
        /// The `auth_stat` value that says why.
        status: u32,
    },
}

impl Rejection {
    /// Returns true if a reserved source port might cure this rejection.
    ///
    /// Many servers refuse requests from ports of 1024 and above, because on
    /// Unix only root can use the ports below. Some of them say so with an
    /// authentication error instead of a protocol-specific status.
    ///
    /// Every authentication error counts, whatever its `auth_stat`. Servers
    /// differ in which value they send to a client on an unprivileged port,
    /// so testing for `AUTH_TOOWEAK` alone would miss some of them. The price
    /// is small: the advice built on this only says that the port may be the
    /// cause.
    pub fn may_need_reserved_port(&self) -> bool {
        matches!(self, Rejection::AuthenticationError { .. })
    }
}

impl fmt::Display for Rejection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rejection::ProgramUnavailable => write!(
                formatter,
                "the server does not offer this RPC program on this port (PROG_UNAVAIL); \
                 check the port number"
            ),
            Rejection::ProgramMismatch { lowest, highest } => write!(
                formatter,
                "the server offers this RPC program only in versions {lowest} to {highest} \
                 (PROG_MISMATCH); nfspulse needs NFS version 3 and MOUNT version 3"
            ),
            Rejection::ProcedureUnavailable => {
                write!(
                    formatter,
                    "the server does not implement this procedure (PROC_UNAVAIL)"
                )
            }
            Rejection::GarbageArguments => write!(
                formatter,
                "the server could not decode the request (GARBAGE_ARGS); this is a bug in \
                 nfspulse or in the server"
            ),
            Rejection::SystemError => write!(
                formatter,
                "the server reported an internal failure (SYSTEM_ERR); check the server's log"
            ),
            Rejection::RpcVersionMismatch { lowest, highest } => write!(
                formatter,
                "the server speaks RPC versions {lowest} to {highest}, not version 2 \
                 (RPC_MISMATCH); it is probably not an NFS server"
            ),
            Rejection::AuthenticationError { status } => {
                let name = match *status {
                    AUTH_STATUS_BAD_CREDENTIAL => "AUTH_BADCRED",
                    AUTH_STATUS_REJECTED_CREDENTIAL => "AUTH_REJECTEDCRED",
                    AUTH_STATUS_BAD_VERIFIER => "AUTH_BADVERF",
                    AUTH_STATUS_REJECTED_VERIFIER => "AUTH_REJECTEDVERF",
                    AUTH_STATUS_TOO_WEAK => "AUTH_TOOWEAK",
                    _ => "unknown reason",
                };
                write!(
                    formatter,
                    "the server refused the credential ({name}, auth_stat {status})"
                )
            }
        }
    }
}

impl Error for Rejection {}

/// Why bytes from a server could not be understood as an RPC reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RpcError {
    /// The XDR encoding was broken.
    Xdr(XdrError),
    /// The message was not a reply. A server should never send a call.
    NotAReply {
        /// The `msg_type` value that was received.
        message_type: u32,
    },
    /// A union discriminant had a value that RFC 5531 does not define.
    UnknownDiscriminant {
        /// Name of the field in RFC 5531.
        field: &'static str,
        /// The value that was received.
        value: u32,
    },
    /// A record was larger than [`MAX_RECORD_SIZE`].
    RecordTooLarge {
        /// Size in bytes that the record would reach.
        size: usize,
    },
}

impl fmt::Display for RpcError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RpcError::Xdr(error) => write!(formatter, "malformed RPC reply: {error}"),
            RpcError::NotAReply { message_type } => write!(
                formatter,
                "malformed RPC reply: message type {message_type} is not a reply"
            ),
            RpcError::UnknownDiscriminant { field, value } => {
                write!(
                    formatter,
                    "malformed RPC reply: {field} has the undefined value {value}"
                )
            }
            RpcError::RecordTooLarge { size } => write!(
                formatter,
                "the server sent a record of at least {size} bytes, above the limit of \
                 {MAX_RECORD_SIZE}; check that the port belongs to an NFS server"
            ),
        }
    }
}

impl Error for RpcError {}

impl From<XdrError> for RpcError {
    fn from(error: XdrError) -> Self {
        RpcError::Xdr(error)
    }
}

/// Rebuilds RPC records from a TCP byte stream (RFC 5531 section 11).
///
/// TCP delivers bytes with no regard for message boundaries: one read may end
/// in the middle of a record mark, or return several records at once. Feed
/// every read to [`RecordAssembler::extend`], then call
/// [`RecordAssembler::next_record`] until it returns `None`.
#[derive(Debug, Default)]
pub struct RecordAssembler {
    /// Bytes received but not yet consumed. It always starts at a record mark.
    unparsed: Vec<u8>,
    /// Data of the fragments already consumed for the record in progress.
    record: Vec<u8>,
}

impl RecordAssembler {
    /// Creates an assembler with nothing buffered.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bytes that were just read from the connection.
    pub fn extend(&mut self, bytes: &[u8]) {
        self.unparsed.extend_from_slice(bytes);
    }

    /// Returns the next complete record without its record marks, or `None`
    /// if more bytes are needed.
    ///
    /// # Errors
    ///
    /// Returns [`RpcError::RecordTooLarge`] as soon as a record mark announces
    /// data that would take the record past [`MAX_RECORD_SIZE`]. The stream
    /// cannot be resynchronized after that, so the caller must close the
    /// connection.
    pub fn next_record(&mut self) -> Result<Option<Vec<u8>>, RpcError> {
        loop {
            let Some(mark_bytes) = self.unparsed.first_chunk::<RECORD_MARK_SIZE>() else {
                return Ok(None);
            };
            let mark = u32::from_be_bytes(*mark_bytes);
            let is_last_fragment = mark & LAST_FRAGMENT_FLAG != 0;
            // The conversion can only fail where `usize` is narrower than 32
            // bits. `usize::MAX` then stands for a length that is too large,
            // and the size check below rejects it.
            let fragment_length = usize::try_from(mark & !LAST_FRAGMENT_FLAG).unwrap_or(usize::MAX);

            // The check uses the announced length, before the data arrives, so
            // an oversized record is rejected without being buffered.
            let record_size = self.record.len().saturating_add(fragment_length);
            if record_size > MAX_RECORD_SIZE {
                return Err(RpcError::RecordTooLarge { size: record_size });
            }

            let fragment_end = RECORD_MARK_SIZE + fragment_length;
            if self.unparsed.len() < fragment_end {
                return Ok(None);
            }
            self.record
                .extend_from_slice(&self.unparsed[RECORD_MARK_SIZE..fragment_end]);
            self.unparsed.drain(..fragment_end);
            if is_last_fragment {
                return Ok(Some(mem::take(&mut self.record)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A NULL call to NFS version 3 with an AUTH_NONE credential, written out
    /// from RFC 5531 sections 9 and 11.
    #[rustfmt::skip]
    const NULL_CALL_RECORD: [u8; 44] = [
        0x80, 0x00, 0x00, 0x28, // record mark: last fragment, 40 bytes
        0x12, 0x34, 0x56, 0x78, // xid
        0x00, 0x00, 0x00, 0x00, // msg_type = CALL
        0x00, 0x00, 0x00, 0x02, // rpcvers = 2
        0x00, 0x01, 0x86, 0xa3, // prog = 100003
        0x00, 0x00, 0x00, 0x03, // vers = 3
        0x00, 0x00, 0x00, 0x00, // proc = 0
        0x00, 0x00, 0x00, 0x00, // cred.flavor = AUTH_NONE
        0x00, 0x00, 0x00, 0x00, // cred.body length = 0
        0x00, 0x00, 0x00, 0x00, // verf.flavor = AUTH_NONE
        0x00, 0x00, 0x00, 0x00, // verf.body length = 0
    ];

    /// A successful reply with no results, as a server answers a NULL call.
    #[rustfmt::skip]
    const NULL_REPLY: [u8; 24] = [
        0x12, 0x34, 0x56, 0x78, // xid
        0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
        0x00, 0x00, 0x00, 0x00, // reply_stat = MSG_ACCEPTED
        0x00, 0x00, 0x00, 0x00, // verf.flavor = AUTH_NONE
        0x00, 0x00, 0x00, 0x00, // verf.body length = 0
        0x00, 0x00, 0x00, 0x00, // accept_stat = SUCCESS
    ];

    const NFS_NULL: Procedure = Procedure {
        program: 100_003,
        version: 3,
        number: 0,
    };

    #[test]
    fn encodes_a_null_call_with_auth_none() {
        let record = encode_call(Xid(0x1234_5678), NFS_NULL, &Credential::None, &[]);
        assert_eq!(record, NULL_CALL_RECORD);
    }

    #[test]
    fn encodes_a_call_with_auth_sys_and_arguments() {
        let auth_sys = AuthSys::try_new(0x2a, "node1".to_string(), 1000, 100).unwrap();
        let procedure = Procedure {
            program: 100_005,
            version: 3,
            number: 1,
        };
        let arguments = [0xde, 0xad, 0xbe, 0xef];
        let record = encode_call(
            Xid(0x0000_0001),
            procedure,
            &Credential::Sys(auth_sys),
            &arguments,
        );
        #[rustfmt::skip]
        let expected = [
            0x80, 0x00, 0x00, 0x48, // record mark: last fragment, 72 bytes
            0x00, 0x00, 0x00, 0x01, // xid
            0x00, 0x00, 0x00, 0x00, // msg_type = CALL
            0x00, 0x00, 0x00, 0x02, // rpcvers = 2
            0x00, 0x01, 0x86, 0xa5, // prog = 100005
            0x00, 0x00, 0x00, 0x03, // vers = 3
            0x00, 0x00, 0x00, 0x01, // proc = 1
            0x00, 0x00, 0x00, 0x01, // cred.flavor = AUTH_SYS
            0x00, 0x00, 0x00, 0x1c, // cred.body length = 28
            0x00, 0x00, 0x00, 0x2a, //   stamp = 42
            0x00, 0x00, 0x00, 0x05, //   machinename length = 5
            b'n', b'o', b'd', b'e', //   "node"
            b'1', 0x00, 0x00, 0x00, //   "1", then 3 bytes of padding
            0x00, 0x00, 0x03, 0xe8, //   uid = 1000
            0x00, 0x00, 0x00, 0x64, //   gid = 100
            0x00, 0x00, 0x00, 0x00, //   gids count = 0
            0x00, 0x00, 0x00, 0x00, // verf.flavor = AUTH_NONE
            0x00, 0x00, 0x00, 0x00, // verf.body length = 0
            0xde, 0xad, 0xbe, 0xef, // arguments
        ];
        assert_eq!(record, expected);
    }

    #[test]
    fn rejects_a_machine_name_longer_than_the_protocol_allows() {
        let name = "x".repeat(256);
        assert_eq!(
            AuthSys::try_new(0, name, 0, 0),
            Err(MachineNameTooLong { length: 256 })
        );
        assert!(AuthSys::try_new(0, "x".repeat(255), 0, 0).is_ok());
    }

    #[test]
    fn xid_sequence_returns_consecutive_identifiers_and_wraps() {
        let mut sequence = XidSequence { next: u32::MAX - 1 };
        assert_eq!(sequence.allocate(), Xid(u32::MAX - 1));
        assert_eq!(sequence.allocate(), Xid(u32::MAX));
        assert_eq!(sequence.allocate(), Xid(0));
    }

    #[test]
    fn decodes_a_successful_reply_without_results() {
        let reply = decode_reply(&NULL_REPLY).unwrap();
        assert_eq!(reply.xid, Xid(0x1234_5678));
        assert_eq!(reply.result, Ok(&[][..]));
    }

    #[test]
    fn decodes_a_successful_reply_with_a_verifier_and_results() {
        #[rustfmt::skip]
        let record = [
            0x00, 0x00, 0x00, 0x09, // xid
            0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
            0x00, 0x00, 0x00, 0x00, // reply_stat = MSG_ACCEPTED
            0x00, 0x00, 0x00, 0x01, // verf.flavor = AUTH_SYS
            0x00, 0x00, 0x00, 0x02, // verf.body length = 2
            0xab, 0xcd, 0x00, 0x00, // verf.body, then 2 bytes of padding
            0x00, 0x00, 0x00, 0x00, // accept_stat = SUCCESS
            0x00, 0x00, 0x08, 0x01, // results
        ];
        let reply = decode_reply(&record).unwrap();
        assert_eq!(reply.xid, Xid(9));
        assert_eq!(reply.result, Ok(&[0x00, 0x00, 0x08, 0x01][..]));
    }

    #[test]
    fn decodes_a_program_mismatch() {
        #[rustfmt::skip]
        let record = [
            0x00, 0x00, 0x00, 0x07, // xid
            0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
            0x00, 0x00, 0x00, 0x00, // reply_stat = MSG_ACCEPTED
            0x00, 0x00, 0x00, 0x00, // verf.flavor = AUTH_NONE
            0x00, 0x00, 0x00, 0x00, // verf.body length = 0
            0x00, 0x00, 0x00, 0x02, // accept_stat = PROG_MISMATCH
            0x00, 0x00, 0x00, 0x04, // mismatch_info.low = 4
            0x00, 0x00, 0x00, 0x04, // mismatch_info.high = 4
        ];
        let reply = decode_reply(&record).unwrap();
        assert_eq!(reply.xid, Xid(7));
        assert_eq!(
            reply.result,
            Err(Rejection::ProgramMismatch {
                lowest: 4,
                highest: 4
            })
        );
    }

    #[test]
    fn decodes_each_accept_status_without_a_body() {
        let cases = [
            (1, Rejection::ProgramUnavailable),
            (3, Rejection::ProcedureUnavailable),
            (4, Rejection::GarbageArguments),
            (5, Rejection::SystemError),
        ];
        for (accept_status, expected) in cases {
            let mut record = NULL_REPLY;
            record[23] = accept_status; // the low byte of accept_stat
            let reply = decode_reply(&record).unwrap();
            assert_eq!(reply.result, Err(expected), "accept_stat {accept_status}");
        }
    }

    #[test]
    fn decodes_an_authentication_error() {
        #[rustfmt::skip]
        let record = [
            0x00, 0x00, 0x00, 0x08, // xid
            0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
            0x00, 0x00, 0x00, 0x01, // reply_stat = MSG_DENIED
            0x00, 0x00, 0x00, 0x01, // reject_stat = AUTH_ERROR
            0x00, 0x00, 0x00, 0x05, // auth_stat = AUTH_TOOWEAK
        ];
        let reply = decode_reply(&record).unwrap();
        let rejection = reply.result.unwrap_err();
        assert_eq!(rejection, Rejection::AuthenticationError { status: 5 });
        assert!(rejection.may_need_reserved_port());
        assert!(rejection.to_string().contains("AUTH_TOOWEAK"));
    }

    #[test]
    fn an_authentication_error_may_need_a_reserved_port_whatever_its_status() {
        // AUTH_BADCRED, AUTH_TOOWEAK, and a value that RFC 5531 does not
        // define.
        for status in [1, 5, 99] {
            let rejection = Rejection::AuthenticationError { status };
            assert!(rejection.may_need_reserved_port(), "auth_stat {status}");
        }
        assert!(!Rejection::ProgramUnavailable.may_need_reserved_port());
    }

    #[test]
    fn names_each_authentication_status_of_the_rfc() {
        let cases = [
            (1, "AUTH_BADCRED"),
            (2, "AUTH_REJECTEDCRED"),
            (3, "AUTH_BADVERF"),
            (4, "AUTH_REJECTEDVERF"),
            (5, "AUTH_TOOWEAK"),
            (99, "unknown reason"),
        ];
        for (status, name) in cases {
            let message = Rejection::AuthenticationError { status }.to_string();
            assert!(message.contains(name), "auth_stat {status}: {message}");
        }
    }

    #[test]
    fn decodes_an_rpc_version_mismatch() {
        #[rustfmt::skip]
        let record = [
            0x00, 0x00, 0x00, 0x08, // xid
            0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
            0x00, 0x00, 0x00, 0x01, // reply_stat = MSG_DENIED
            0x00, 0x00, 0x00, 0x00, // reject_stat = RPC_MISMATCH
            0x00, 0x00, 0x00, 0x03, // mismatch_info.low = 3
            0x00, 0x00, 0x00, 0x04, // mismatch_info.high = 4
        ];
        let reply = decode_reply(&record).unwrap();
        assert_eq!(
            reply.result,
            Err(Rejection::RpcVersionMismatch {
                lowest: 3,
                highest: 4
            })
        );
    }

    #[test]
    fn rejects_a_reply_truncated_at_any_point() {
        for length in 0..NULL_REPLY.len() {
            let result = decode_reply(&NULL_REPLY[..length]);
            assert!(
                matches!(result, Err(RpcError::Xdr(XdrError::Truncated { .. }))),
                "a reply cut to {length} bytes gave {result:?}"
            );
        }
    }

    #[test]
    fn rejects_a_call_where_a_reply_is_expected() {
        // Everything after the record mark of a call is a call message.
        let result = decode_reply(&NULL_CALL_RECORD[RECORD_MARK_SIZE..]);
        assert_eq!(result, Err(RpcError::NotAReply { message_type: 0 }));
    }

    #[test]
    fn rejects_undefined_discriminants() {
        let mut record = NULL_REPLY;
        record[11] = 2; // the low byte of reply_stat
        assert_eq!(
            decode_reply(&record),
            Err(RpcError::UnknownDiscriminant {
                field: "reply_stat",
                value: 2
            })
        );

        let mut record = NULL_REPLY;
        record[23] = 6; // the low byte of accept_stat
        assert_eq!(
            decode_reply(&record),
            Err(RpcError::UnknownDiscriminant {
                field: "accept_stat",
                value: 6
            })
        );
    }

    #[test]
    fn rejects_an_oversized_verifier() {
        let mut record = NULL_REPLY;
        // verf.body length = 401, one more than `opaque_auth` allows.
        record[18] = 0x01;
        record[19] = 0x91;
        assert_eq!(
            decode_reply(&record),
            Err(RpcError::Xdr(XdrError::TooLong {
                length: 401,
                maximum: 400
            }))
        );
    }

    #[test]
    fn rejects_trailing_bytes_after_a_rejection() {
        #[rustfmt::skip]
        let record = [
            0x00, 0x00, 0x00, 0x08, // xid
            0x00, 0x00, 0x00, 0x01, // msg_type = REPLY
            0x00, 0x00, 0x00, 0x01, // reply_stat = MSG_DENIED
            0x00, 0x00, 0x00, 0x01, // reject_stat = AUTH_ERROR
            0x00, 0x00, 0x00, 0x05, // auth_stat = AUTH_TOOWEAK
            0x00, 0x00, 0x00, 0x00, // not part of the message
        ];
        assert_eq!(
            decode_reply(&record),
            Err(RpcError::Xdr(XdrError::TrailingBytes { count: 4 }))
        );
    }

    /// Returns `data` as the last fragment of a record: a record mark with
    /// the flag for the last fragment, then the data.
    fn last_fragment(data: &[u8]) -> Vec<u8> {
        let mark = data.len() as u32 | LAST_FRAGMENT_FLAG;
        let mut bytes = mark.to_be_bytes().to_vec();
        bytes.extend_from_slice(data);
        bytes
    }

    /// Returns `data` as a fragment that another fragment of the same record
    /// follows: a record mark without the flag, then the data.
    fn earlier_fragment(data: &[u8]) -> Vec<u8> {
        let mark = data.len() as u32;
        let mut bytes = mark.to_be_bytes().to_vec();
        bytes.extend_from_slice(data);
        bytes
    }

    #[test]
    fn assembles_a_record_delivered_in_one_piece() {
        let mut assembler = RecordAssembler::new();
        assembler.extend(&last_fragment(&NULL_REPLY));
        assert_eq!(assembler.next_record(), Ok(Some(NULL_REPLY.to_vec())));
        assert_eq!(assembler.next_record(), Ok(None));
    }

    #[test]
    fn assembles_a_record_delivered_one_byte_at_a_time() {
        let stream = last_fragment(&NULL_REPLY);
        let mut assembler = RecordAssembler::new();
        for (index, byte) in stream.iter().enumerate() {
            assembler.extend(&[*byte]);
            let record = assembler.next_record().unwrap();
            if index + 1 < stream.len() {
                assert_eq!(record, None, "a record appeared after {} bytes", index + 1);
            } else {
                assert_eq!(record, Some(NULL_REPLY.to_vec()));
            }
        }
    }

    #[test]
    fn assembles_a_record_split_into_several_fragments() {
        #[rustfmt::skip]
        let stream = [
            0x00, 0x00, 0x00, 0x03, // record mark: not last, 3 bytes
            0x01, 0x02, 0x03,
            0x00, 0x00, 0x00, 0x00, // record mark: not last, 0 bytes
            0x80, 0x00, 0x00, 0x02, // record mark: last fragment, 2 bytes
            0x04, 0x05,
        ];
        let mut assembler = RecordAssembler::new();
        assembler.extend(&stream);
        assert_eq!(assembler.next_record(), Ok(Some(vec![1, 2, 3, 4, 5])));
        assert_eq!(assembler.next_record(), Ok(None));
    }

    #[test]
    fn assembles_several_records_from_one_read() {
        let mut stream = last_fragment(&[1, 1]);
        stream.extend(last_fragment(&[2, 2, 2]));
        stream.extend(last_fragment(&[]));
        // The start of a fourth record, which is still incomplete.
        stream.extend([0x80, 0x00]);

        let mut assembler = RecordAssembler::new();
        assembler.extend(&stream);
        assert_eq!(assembler.next_record(), Ok(Some(vec![1, 1])));
        assert_eq!(assembler.next_record(), Ok(Some(vec![2, 2, 2])));
        assert_eq!(assembler.next_record(), Ok(Some(vec![])));
        assert_eq!(assembler.next_record(), Ok(None));
    }

    #[test]
    fn rejects_an_oversized_fragment_from_its_mark_alone() {
        let mut assembler = RecordAssembler::new();
        // Last fragment, 64 KiB + 1 bytes. None of the data has arrived.
        assembler.extend(&[0x80, 0x01, 0x00, 0x01]);
        assert_eq!(
            assembler.next_record(),
            Err(RpcError::RecordTooLarge {
                size: MAX_RECORD_SIZE + 1
            })
        );
    }

    #[test]
    fn accepts_a_record_of_exactly_the_maximum_size() {
        let data = vec![0x5a; MAX_RECORD_SIZE];
        let mut assembler = RecordAssembler::new();
        assembler.extend(&last_fragment(&data));
        assert_eq!(assembler.next_record(), Ok(Some(data)));
    }

    #[test]
    fn rejects_fragments_that_add_up_to_an_oversized_record() {
        let half = vec![0; MAX_RECORD_SIZE / 2];
        let mut assembler = RecordAssembler::new();
        assembler.extend(&earlier_fragment(&half));
        assembler.extend(&earlier_fragment(&half));
        assert_eq!(assembler.next_record(), Ok(None));
        // One more byte takes the record over the limit.
        assembler.extend(&[0x80, 0x00, 0x00, 0x01]);
        assert_eq!(
            assembler.next_record(),
            Err(RpcError::RecordTooLarge {
                size: MAX_RECORD_SIZE + 1
            })
        );
    }

    #[test]
    fn rejects_text_from_a_server_that_is_not_rpc() {
        // "HTTP" read as a record mark is a fragment of over a gigabyte.
        let mut assembler = RecordAssembler::new();
        assembler.extend(b"HTTP/1.1 400 Bad Request\r\n");
        assert!(matches!(
            assembler.next_record(),
            Err(RpcError::RecordTooLarge { .. })
        ));
    }

    /// A tiny deterministic generator, so the test needs no extra crate and
    /// fails the same way every time.
    fn next_pseudo_random(state: &mut u32) -> u32 {
        *state ^= *state << 13;
        *state ^= *state >> 17;
        *state ^= *state << 5;
        *state
    }

    #[test]
    fn arbitrary_bytes_never_panic() {
        let mut state = 0x1234_5678;
        for _ in 0..2000 {
            let length = (next_pseudo_random(&mut state) % 96) as usize;
            let mut bytes = Vec::with_capacity(length);
            for _ in 0..length {
                // Mostly small values, so that lengths and discriminants are
                // often plausible and decoding gets past the first field.
                let byte = match next_pseudo_random(&mut state) % 4 {
                    0 => next_pseudo_random(&mut state) as u8,
                    _ => (next_pseudo_random(&mut state) % 3) as u8,
                };
                bytes.push(byte);
            }
            // Only the absence of a panic matters, so the results are dropped.
            let _ = decode_reply(&bytes);
            let mut assembler = RecordAssembler::new();
            assembler.extend(&bytes);
            while let Ok(Some(_)) = assembler.next_record() {}
        }
    }
}
