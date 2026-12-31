//! The two MOUNT version 3 procedures that nfspulse calls, from RFC 1813
//! appendix I.
//!
//! NFS itself has no way to turn a path into a file handle from nothing:
//! every NFS call needs a handle to start from. The MOUNT service hands out
//! that first handle. MNT maps the path of an export to the file handle of
//! its root directory, and nfspulse then reads that directory's attributes
//! with GETATTR.
//!
//! Despite its name, MNT mounts nothing. Its one side effect is an entry in a
//! list of clients that the server keeps for administrators to look at, and
//! UMNT removes that entry again.

use std::error::Error;
use std::fmt;

use crate::nfs3::{FileHandle, MAX_FILE_HANDLE_SIZE};
use crate::rpc::Procedure;
use crate::xdr::{XdrError, XdrReader, XdrWriter};

/// The RPC program number of the MOUNT service (RFC 1813 section 5.1.2,
/// `PROGRAM`). The port mapper is asked for it by this number.
pub const PROGRAM: u32 = 100_005;
/// The protocol version this module speaks (RFC 1813 section 5.1.2,
/// `VERSION`). It is the one that returns NFS version 3 file handles.
pub const VERSION: u32 = 3;
/// Procedure number of `MOUNTPROC3_MNT` (RFC 1813 section 5.2.1).
const PROCEDURE_MNT: u32 = 1;
/// Procedure number of `MOUNTPROC3_UMNT` (RFC 1813 section 5.2.3).
const PROCEDURE_UMNT: u32 = 3;

/// Largest export path in bytes (RFC 1813 section 5.1.4, `MNTPATHLEN`).
pub const MAX_PATH_LENGTH: usize = 1024;

/// `mountstat3` value `MNT3_OK` (RFC 1813 section 5.1.5).
const STATUS_OK: u32 = 0;
/// `mountstat3` value `MNT3ERR_PERM` (RFC 1813 section 5.1.5).
const STATUS_NOT_OWNER: u32 = 1;
/// `mountstat3` value `MNT3ERR_NOENT` (RFC 1813 section 5.1.5).
const STATUS_NO_SUCH_PATH: u32 = 2;
/// `mountstat3` value `MNT3ERR_IO` (RFC 1813 section 5.1.5).
const STATUS_IO_ERROR: u32 = 5;
/// `mountstat3` value `MNT3ERR_ACCES` (RFC 1813 section 5.1.5).
const STATUS_ACCESS_DENIED: u32 = 13;
/// `mountstat3` value `MNT3ERR_NOTDIR` (RFC 1813 section 5.1.5).
const STATUS_NOT_A_DIRECTORY: u32 = 20;
/// `mountstat3` value `MNT3ERR_INVAL` (RFC 1813 section 5.1.5).
const STATUS_INVALID_ARGUMENT: u32 = 22;
/// `mountstat3` value `MNT3ERR_NAMETOOLONG` (RFC 1813 section 5.1.5).
const STATUS_NAME_TOO_LONG: u32 = 63;
/// `mountstat3` value `MNT3ERR_NOTSUPP` (RFC 1813 section 5.1.5).
const STATUS_NOT_SUPPORTED: u32 = 10_004;
/// `mountstat3` value `MNT3ERR_SERVERFAULT` (RFC 1813 section 5.1.5).
const STATUS_SERVER_FAULT: u32 = 10_006;

/// `MOUNTPROC3_MNT` (RFC 1813 section 5.2.1): takes the path of an export and
/// returns the file handle of its root directory.
pub const MNT: Procedure = Procedure {
    program: PROGRAM,
    version: VERSION,
    number: PROCEDURE_MNT,
};

/// `MOUNTPROC3_UMNT` (RFC 1813 section 5.2.3): takes the path of an export
/// and removes the caller from the server's list of clients that mounted it.
pub const UMNT: Procedure = Procedure {
    program: PROGRAM,
    version: VERSION,
    number: PROCEDURE_UMNT,
};

/// The path of an export on the server (RFC 1813 section 5.1.5, `dirpath`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPath {
    path: String,
}

impl ExportPath {
    /// Creates an export path.
    ///
    /// # Errors
    ///
    /// Returns an [`ExportPathError`] if the path is empty or longer than the
    /// protocol can carry.
    pub fn try_new(path: &str) -> Result<Self, ExportPathError> {
        if path.is_empty() {
            return Err(ExportPathError::Empty);
        }
        if path.len() > MAX_PATH_LENGTH {
            return Err(ExportPathError::TooLong { length: path.len() });
        }
        Ok(Self {
            path: path.to_string(),
        })
    }

    /// Returns the path as text.
    pub fn as_str(&self) -> &str {
        &self.path
    }
}

impl fmt::Display for ExportPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.path)
    }
}

/// The error returned by [`ExportPath::try_new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportPathError {
    /// The path has no characters.
    Empty,
    /// The path is longer than [`MAX_PATH_LENGTH`].
    TooLong {
        /// Length of the rejected path in bytes.
        length: usize,
    },
}

impl fmt::Display for ExportPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExportPathError::Empty => {
                write!(
                    formatter,
                    "the export path is empty; give a path such as /data"
                )
            }
            ExportPathError::TooLong { length } => write!(
                formatter,
                "the export path is {length} bytes long, but the MOUNT protocol carries at most \
                 {MAX_PATH_LENGTH}"
            ),
        }
    }
}

impl Error for ExportPathError {}

/// Encodes the arguments of an MNT or a UMNT call. Both take the path of an
/// export and nothing else.
// RFC 1813 section 5.2.1: `mountres3 MOUNTPROC3_MNT(dirpath) = 1;` and
// section 5.2.3: `void MOUNTPROC3_UMNT(dirpath) = 3;`. Section 5.1.5:
// `dirpath` is a string of at most 1024 bytes.
pub fn encode_path_argument(path: &ExportPath) -> Vec<u8> {
    let mut arguments = XdrWriter::new();
    arguments.write_string(path.as_str());
    arguments.into_bytes()
}

/// What a server answered to an MNT call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MntOutcome {
    /// The server granted the request. This is the file handle of the
    /// export's root directory.
    Granted(FileHandle),
    /// The server refused the request and gave this status as its reason.
    Refused(MountStatus),
}

/// Decodes the results of an MNT call.
///
/// A refusal is a well-formed answer, so it is an [`MntOutcome`] and not an
/// error.
///
/// # Errors
///
/// Returns a [`MountError`] if the results are not encoded as the protocol
/// describes.
// RFC 1813 section 5.2.1: `mountres3` is a union on `mountstat3`. `MNT3_OK`
// carries `mountres3_ok`: `fhandle`, an opaque of at most 64 bytes, and
// `auth_flavors`, a variable-length array of integers. Every other status
// carries nothing.
pub fn decode_mnt_result(results: &[u8]) -> Result<MntOutcome, MountError> {
    let mut reader = XdrReader::new(results);
    let status = reader.read_u32()?;
    if status != STATUS_OK {
        reader.finish()?;
        return Ok(MntOutcome::Refused(MountStatus(status)));
    }
    let handle_bytes = reader.read_opaque(MAX_FILE_HANDLE_SIZE)?;
    skip_auth_flavors(&mut reader)?;
    reader.finish()?;
    let handle = FileHandle::try_new(handle_bytes)
        .expect("the opaque was read with the file handle size as its maximum length");
    Ok(MntOutcome::Granted(handle))
}

/// Reads past the list of authentication flavors that the export accepts.
///
/// nfspulse supports one flavor, AUTH_SYS, and does not consult the list:
/// some servers answer the GETATTR of an export's root whatever the list
/// says, so the outcome of the GETATTR probe is the better evidence. The
/// list is still read item by item, so that a count that promises more than
/// the reply holds is caught as a malformed reply.
// RFC 4506 section 4.13: a variable-length array is an element count followed
// by that many elements.
fn skip_auth_flavors(reader: &mut XdrReader<'_>) -> Result<(), XdrError> {
    let flavor_count = reader.read_u32()?;
    for _ in 0..flavor_count {
        reader.read_u32()?;
    }
    Ok(())
}

/// Checks the results of a UMNT call.
///
/// # Errors
///
/// Returns [`MountError::Malformed`] if the server sent any result bytes.
// RFC 1813 section 5.2.3: `void MOUNTPROC3_UMNT(dirpath) = 3;`
pub fn decode_umnt_result(results: &[u8]) -> Result<(), MountError> {
    XdrReader::new(results).finish()?;
    Ok(())
}

/// The status of an MNT call that the server refused (RFC 1813 section
/// 5.1.5, `mountstat3`, any value except `MNT3_OK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountStatus(pub u32);

impl MountStatus {
    /// Returns true if the server refused because of who is asking, and not
    /// because of what was asked for.
    ///
    /// A server answers this way when the export's client list does not
    /// include the caller, and also when the export demands a source port
    /// below 1024 and the request came from a higher one.
    pub fn is_access_error(&self) -> bool {
        matches!(self.0, STATUS_NOT_OWNER | STATUS_ACCESS_DENIED)
    }
}

impl fmt::Display for MountStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            STATUS_NOT_OWNER => write!(formatter, "not permitted (MNT3ERR_PERM)"),
            STATUS_NO_SUCH_PATH => write!(formatter, "no such export (MNT3ERR_NOENT)"),
            STATUS_IO_ERROR => write!(formatter, "I/O error on the server (MNT3ERR_IO)"),
            STATUS_ACCESS_DENIED => write!(formatter, "permission denied (MNT3ERR_ACCES)"),
            STATUS_NOT_A_DIRECTORY => write!(formatter, "not a directory (MNT3ERR_NOTDIR)"),
            STATUS_INVALID_ARGUMENT => write!(formatter, "invalid argument (MNT3ERR_INVAL)"),
            STATUS_NAME_TOO_LONG => write!(formatter, "path too long (MNT3ERR_NAMETOOLONG)"),
            STATUS_NOT_SUPPORTED => {
                write!(formatter, "operation not supported (MNT3ERR_NOTSUPP)")
            }
            STATUS_SERVER_FAULT => {
                write!(formatter, "failure on the server (MNT3ERR_SERVERFAULT)")
            }
            status => write!(formatter, "MOUNT status {status}"),
        }
    }
}

/// Why the results of a MOUNT call could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountError {
    /// The results were not encoded as RFC 1813 describes.
    Malformed(XdrError),
}

impl fmt::Display for MountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MountError::Malformed(error) => write!(formatter, "malformed MOUNT reply: {error}"),
        }
    }
}

impl Error for MountError {}

impl From<XdrError> for MountError {
    fn from(error: XdrError) -> Self {
        MountError::Malformed(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The results of a successful MNT, written out by hand from RFC 1813
    /// section 5.2.1.
    #[rustfmt::skip]
    const MNT_RESULT_BYTES: [u8; 28] = [
        0x00, 0x00, 0x00, 0x00, // fhs_status: MNT3_OK
        0x00, 0x00, 0x00, 0x06, // fhandle: length of the file handle
        0xf1, 0xf2, 0xf3, 0xf4, // fhandle: the handle's bytes
        0xf5, 0xf6,             // fhandle: the handle's last bytes
        0x00, 0x00,             // padding to a multiple of four bytes
        0x00, 0x00, 0x00, 0x02, // auth_flavors: two entries
        0x00, 0x00, 0x00, 0x01, // auth_flavors[0]: AUTH_SYS
        0x00, 0x05, 0xf3, 0x73, // auth_flavors[1]: 390003, Kerberos 5
    ];

    fn export_path(path: &str) -> ExportPath {
        ExportPath::try_new(path).unwrap()
    }

    #[test]
    fn procedures_address_mount_version_three() {
        assert_eq!(
            MNT,
            Procedure {
                program: 100_005,
                version: 3,
                number: 1
            }
        );
        assert_eq!(
            UMNT,
            Procedure {
                program: 100_005,
                version: 3,
                number: 3
            }
        );
    }

    #[test]
    fn export_path_must_have_between_1_and_1024_bytes() {
        assert_eq!(export_path("/data").as_str(), "/data");
        assert_eq!(ExportPath::try_new(""), Err(ExportPathError::Empty));
        assert!(ExportPath::try_new(&"a".repeat(1024)).is_ok());
        assert_eq!(
            ExportPath::try_new(&"a".repeat(1025)),
            Err(ExportPathError::TooLong { length: 1025 })
        );
    }

    #[test]
    fn encodes_the_export_path_as_a_padded_string() {
        #[rustfmt::skip]
        let expected = [
            0x00, 0x00, 0x00, 0x05, // dirpath: length of the string
            b'/', b'd', b'a', b't', // dirpath: the characters
            b'a',                   // dirpath: the last character
            0x00, 0x00, 0x00,       // padding to a multiple of four bytes
        ];
        assert_eq!(encode_path_argument(&export_path("/data")), expected);
    }

    #[test]
    fn decodes_the_file_handle_of_a_granted_mount() {
        let handle = FileHandle::try_new(&[0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6]).unwrap();
        assert_eq!(
            decode_mnt_result(&MNT_RESULT_BYTES),
            Ok(MntOutcome::Granted(handle))
        );
    }

    #[test]
    fn decodes_a_refusal_without_a_file_handle() {
        #[rustfmt::skip]
        let access_denied = [
            0x00, 0x00, 0x00, 0x0d, // fhs_status: MNT3ERR_ACCES (13)
        ];
        assert_eq!(
            decode_mnt_result(&access_denied),
            Ok(MntOutcome::Refused(MountStatus(13)))
        );
    }

    #[test]
    fn only_permission_statuses_are_access_errors() {
        assert!(MountStatus(1).is_access_error());
        assert!(MountStatus(13).is_access_error());
        assert!(!MountStatus(2).is_access_error());
        assert!(!MountStatus(10_006).is_access_error());
    }

    #[test]
    fn a_status_from_the_rfc_is_shown_with_its_name() {
        assert!(MountStatus(13).to_string().contains("MNT3ERR_ACCES"));
    }

    #[test]
    fn an_unknown_status_is_shown_as_its_number() {
        assert!(MountStatus(4242).to_string().contains("4242"));
    }

    #[test]
    fn rejects_mnt_results_cut_short_at_any_length() {
        for length in 0..MNT_RESULT_BYTES.len() {
            let result = decode_mnt_result(&MNT_RESULT_BYTES[..length]);
            assert!(
                matches!(
                    result,
                    Err(MountError::Malformed(XdrError::Truncated { .. }))
                ),
                "a result cut to {length} bytes decoded as {result:?}"
            );
        }
    }

    #[test]
    fn rejects_a_file_handle_longer_than_64_bytes() {
        let mut oversized = vec![
            0x00, 0x00, 0x00, 0x00, // fhs_status: MNT3_OK
            0x00, 0x00, 0x00, 0x44, // fhandle: a length of 68 bytes
        ];
        oversized.extend_from_slice(&[0xf1; 68]);
        oversized.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // auth_flavors: none
        assert_eq!(
            decode_mnt_result(&oversized),
            Err(MountError::Malformed(XdrError::TooLong {
                length: 68,
                maximum: 64
            }))
        );
    }

    #[test]
    fn rejects_a_flavor_count_that_promises_more_than_the_reply_holds() {
        let mut corrupt = MNT_RESULT_BYTES;
        // The count of authentication flavors becomes four billion.
        corrupt[16..20].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
        assert!(matches!(
            decode_mnt_result(&corrupt),
            Err(MountError::Malformed(XdrError::Truncated { .. }))
        ));
    }

    #[test]
    fn rejects_bytes_after_the_results() {
        let mut too_long = MNT_RESULT_BYTES.to_vec();
        too_long.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(
            decode_mnt_result(&too_long),
            Err(MountError::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }

    #[test]
    fn umnt_result_must_be_empty() {
        assert_eq!(decode_umnt_result(&[]), Ok(()));
        assert_eq!(
            decode_umnt_result(&[0, 0, 0, 0]),
            Err(MountError::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }
}
