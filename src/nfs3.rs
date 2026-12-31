//! The two NFS version 3 procedures that nfspulse calls, from RFC 1813.
//!
//! Both are read-only and change nothing on the server. NULL does no work at
//! all, so its latency is the cost of a round trip through the server's RPC
//! layer. GETATTR reads the attributes of one object, here the root directory
//! of an export. On top of what NULL does, the server must check the
//! credential and the export, find the object, and read its attributes. That
//! extra work is what nfspulse calls the metadata path.

use std::error::Error;
use std::fmt;

use crate::rpc::Procedure;
use crate::xdr::{XdrError, XdrReader, XdrWriter};

/// The TCP port NFS servers listen on (RFC 1813 section 2.3).
pub const DEFAULT_PORT: u16 = 2049;

/// The RPC program number of NFS (RFC 1813 section 2.2, `PROGRAM`).
const NFS_PROGRAM: u32 = 100_003;
/// The protocol version this module speaks (RFC 1813 section 2.2, `VERSION`).
const NFS_VERSION: u32 = 3;
/// Procedure number of `NFSPROC3_NULL` (RFC 1813 section 3.3.0).
const PROCEDURE_NULL: u32 = 0;
/// Procedure number of `NFSPROC3_GETATTR` (RFC 1813 section 3.3.1).
const PROCEDURE_GETATTR: u32 = 1;

/// Largest file handle in bytes (RFC 1813 section 2.4, `NFS3_FHSIZE`).
pub const MAX_FILE_HANDLE_SIZE: usize = 64;

/// `nfsstat3` value `NFS3_OK` (RFC 1813 section 2.5).
const STATUS_OK: u32 = 0;
/// `nfsstat3` value `NFS3ERR_PERM` (RFC 1813 section 2.5).
const STATUS_NOT_OWNER: u32 = 1;
/// `nfsstat3` value `NFS3ERR_IO` (RFC 1813 section 2.5).
const STATUS_IO_ERROR: u32 = 5;
/// `nfsstat3` value `NFS3ERR_ACCES` (RFC 1813 section 2.5).
const STATUS_ACCESS_DENIED: u32 = 13;
/// `nfsstat3` value `NFS3ERR_STALE` (RFC 1813 section 2.5).
const STATUS_STALE_HANDLE: u32 = 70;
/// `nfsstat3` value `NFS3ERR_BADHANDLE` (RFC 1813 section 2.5).
const STATUS_BAD_HANDLE: u32 = 10_001;
/// `nfsstat3` value `NFS3ERR_SERVERFAULT` (RFC 1813 section 2.5).
const STATUS_SERVER_FAULT: u32 = 10_006;
/// `nfsstat3` value `NFS3ERR_JUKEBOX` (RFC 1813 section 2.5).
const STATUS_TRY_LATER: u32 = 10_008;

/// `ftype3` value `NF3REG` (RFC 1813 section 2.6).
const FILE_TYPE_REGULAR: u32 = 1;
/// `ftype3` value `NF3DIR` (RFC 1813 section 2.6).
const FILE_TYPE_DIRECTORY: u32 = 2;
/// `ftype3` value `NF3BLK` (RFC 1813 section 2.6).
const FILE_TYPE_BLOCK_DEVICE: u32 = 3;
/// `ftype3` value `NF3CHR` (RFC 1813 section 2.6).
const FILE_TYPE_CHARACTER_DEVICE: u32 = 4;
/// `ftype3` value `NF3LNK` (RFC 1813 section 2.6).
const FILE_TYPE_SYMBOLIC_LINK: u32 = 5;
/// `ftype3` value `NF3SOCK` (RFC 1813 section 2.6).
const FILE_TYPE_SOCKET: u32 = 6;
/// `ftype3` value `NF3FIFO` (RFC 1813 section 2.6).
const FILE_TYPE_FIFO: u32 = 7;

/// `NFSPROC3_NULL` (RFC 1813 section 3.3.0): takes nothing, returns nothing.
pub const NULL: Procedure = Procedure {
    program: NFS_PROGRAM,
    version: NFS_VERSION,
    number: PROCEDURE_NULL,
};

/// `NFSPROC3_GETATTR` (RFC 1813 section 3.3.1): takes a file handle and
/// returns the attributes of the object it names.
pub const GETATTR: Procedure = Procedure {
    program: NFS_PROGRAM,
    version: NFS_VERSION,
    number: PROCEDURE_GETATTR,
};

/// An NFS version 3 file handle (RFC 1813 section 2.6, `nfs_fh3`): up to 64
/// bytes that name one object on the server.
///
/// Only the server knows what the bytes mean. A client gets a handle from
/// the server and hands the same bytes back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHandle {
    bytes: Vec<u8>,
}

impl FileHandle {
    /// Creates a file handle from the bytes a server sent.
    ///
    /// # Errors
    ///
    /// Returns [`FileHandleTooLong`] if there are more bytes than the
    /// protocol allows in a handle.
    pub fn try_new(bytes: &[u8]) -> Result<Self, FileHandleTooLong> {
        if bytes.len() > MAX_FILE_HANDLE_SIZE {
            return Err(FileHandleTooLong {
                length: bytes.len(),
            });
        }
        Ok(Self {
            bytes: bytes.to_vec(),
        })
    }

    /// Returns the bytes of the handle.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// The error returned by [`FileHandle::try_new`] for an oversized handle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileHandleTooLong {
    /// Length of the rejected handle in bytes.
    pub length: usize,
}

impl fmt::Display for FileHandleTooLong {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "a file handle of {} bytes is longer than the {MAX_FILE_HANDLE_SIZE} bytes that NFS \
             version 3 allows",
            self.length
        )
    }
}

impl Error for FileHandleTooLong {}

/// Checks the results of a NULL call.
///
/// # Errors
///
/// Returns [`Nfs3Error::Malformed`] if the server sent any result bytes. NULL
/// returns `void`, so anything else means the reply is not what it seems.
// RFC 1813 section 3.3.0: `void NFSPROC3_NULL(void) = 0;`
pub fn decode_null_result(results: &[u8]) -> Result<(), Nfs3Error> {
    XdrReader::new(results).finish()?;
    Ok(())
}

/// Encodes the arguments of a GETATTR call for the object that `object`
/// names.
// RFC 1813 section 3.3.1: `GETATTR3args` is one `nfs_fh3`. RFC 1813 section
// 2.6: `nfs_fh3` is a variable-length opaque of at most 64 bytes.
pub fn encode_getattr_arguments(object: &FileHandle) -> Vec<u8> {
    let mut arguments = XdrWriter::new();
    arguments.write_opaque(object.as_bytes());
    arguments.into_bytes()
}

/// What a server answered to a GETATTR call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GetattrOutcome {
    /// The server carried out the call. These are the attributes of the
    /// object that was asked about.
    Attributes(FileAttributes),
    /// The server did not carry out the call and gave this status as its
    /// reason.
    Failed(NfsStatus),
}

/// Decodes the results of a GETATTR call.
///
/// A status other than success is a well-formed answer, so it is a
/// [`GetattrOutcome`] and not an error.
///
/// # Errors
///
/// Returns an [`Nfs3Error`] if the results are not encoded as the protocol
/// describes.
// RFC 1813 section 3.3.1: `GETATTR3res` is a union on `nfsstat3`. `NFS3_OK`
// carries `GETATTR3resok`, which is one `fattr3`. Every other status carries
// nothing.
pub fn decode_getattr_result(results: &[u8]) -> Result<GetattrOutcome, Nfs3Error> {
    let mut reader = XdrReader::new(results);
    let status = reader.read_u32()?;
    if status != STATUS_OK {
        reader.finish()?;
        return Ok(GetattrOutcome::Failed(NfsStatus(status)));
    }
    let attributes = decode_file_attributes(&mut reader)?;
    reader.finish()?;
    Ok(GetattrOutcome::Attributes(attributes))
}

// RFC 1813 section 2.6: `fattr3` is `type`, `mode`, `nlink`, `uid`, `gid`,
// `size`, `used`, `rdev`, `fsid`, `fileid`, `atime`, `mtime`, `ctime`. The
// sizes and identifiers are 64-bit, `rdev` is a `specdata3` of two 32-bit
// words, and the rest are 32-bit.
fn decode_file_attributes(reader: &mut XdrReader<'_>) -> Result<FileAttributes, Nfs3Error> {
    let file_type = decode_file_type(reader.read_u32()?)?;
    let mode = reader.read_u32()?;
    let link_count = reader.read_u32()?;
    let uid = reader.read_u32()?;
    let gid = reader.read_u32()?;
    let size = reader.read_u64()?;
    let used = reader.read_u64()?;
    let special_data_1 = reader.read_u32()?;
    let special_data_2 = reader.read_u32()?;
    let file_system_id = reader.read_u64()?;
    let file_id = reader.read_u64()?;
    let access_time = decode_time(reader)?;
    let modify_time = decode_time(reader)?;
    let change_time = decode_time(reader)?;
    Ok(FileAttributes {
        file_type,
        mode,
        link_count,
        uid,
        gid,
        size,
        used,
        special_data_1,
        special_data_2,
        file_system_id,
        file_id,
        access_time,
        modify_time,
        change_time,
    })
}

// RFC 1813 section 2.6: `ftype3` is an enumeration with the values 1 to 7.
fn decode_file_type(value: u32) -> Result<FileType, Nfs3Error> {
    match value {
        FILE_TYPE_REGULAR => Ok(FileType::Regular),
        FILE_TYPE_DIRECTORY => Ok(FileType::Directory),
        FILE_TYPE_BLOCK_DEVICE => Ok(FileType::BlockDevice),
        FILE_TYPE_CHARACTER_DEVICE => Ok(FileType::CharacterDevice),
        FILE_TYPE_SYMBOLIC_LINK => Ok(FileType::SymbolicLink),
        FILE_TYPE_SOCKET => Ok(FileType::Socket),
        FILE_TYPE_FIFO => Ok(FileType::Fifo),
        _ => Err(Nfs3Error::UnknownFileType { value }),
    }
}

// RFC 1813 section 2.6: `nfstime3` is `seconds` and `nseconds`, both 32-bit.
fn decode_time(reader: &mut XdrReader<'_>) -> Result<NfsTime, Nfs3Error> {
    let seconds = reader.read_u32()?;
    let nanoseconds = reader.read_u32()?;
    Ok(NfsTime {
        seconds,
        nanoseconds,
    })
}

/// The attributes of a file system object (RFC 1813 section 2.6, `fattr3`).
///
/// nfspulse makes no use of the values. It decodes them in full so that a
/// GETATTR probe counts as answered only when the server sent a complete and
/// well-formed set of attributes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileAttributes {
    /// What kind of object this is.
    pub file_type: FileType,
    /// The permission bits.
    pub mode: u32,
    /// Number of hard links to the object.
    pub link_count: u32,
    /// The owner.
    pub uid: u32,
    /// The owning group.
    pub gid: u32,
    /// Size of the object in bytes.
    pub size: u64,
    /// Bytes of storage the object occupies.
    pub used: u64,
    /// For a device, its major number. Otherwise the server's business.
    pub special_data_1: u32,
    /// For a device, its minor number. Otherwise the server's business.
    pub special_data_2: u32,
    /// Identifier of the file system that holds the object.
    pub file_system_id: u64,
    /// Identifier of the object within its file system.
    pub file_id: u64,
    /// When the object was last read.
    pub access_time: NfsTime,
    /// When the object's data was last changed.
    pub modify_time: NfsTime,
    /// When the object's attributes were last changed.
    pub change_time: NfsTime,
}

/// The kind of a file system object (RFC 1813 section 2.6, `ftype3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileType {
    /// `NF3REG`: a regular file.
    Regular,
    /// `NF3DIR`: a directory.
    Directory,
    /// `NF3BLK`: a block device.
    BlockDevice,
    /// `NF3CHR`: a character device.
    CharacterDevice,
    /// `NF3LNK`: a symbolic link.
    SymbolicLink,
    /// `NF3SOCK`: a socket.
    Socket,
    /// `NF3FIFO`: a named pipe.
    Fifo,
}

/// A point in time as NFS encodes it (RFC 1813 section 2.6, `nfstime3`),
/// counted from the start of 1970 in UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NfsTime {
    /// Whole seconds.
    pub seconds: u32,
    /// Nanoseconds within the second.
    pub nanoseconds: u32,
}

/// The status of an NFS call that the server did not carry out (RFC 1813
/// section 2.5, `nfsstat3`, any value except `NFS3_OK`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NfsStatus(pub u32);

impl fmt::Display for NfsStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            STATUS_NOT_OWNER => write!(
                formatter,
                "not permitted (NFS3ERR_PERM); the server does not let this user read the \
                 attributes of the export's root"
            ),
            STATUS_ACCESS_DENIED => write!(
                formatter,
                "permission denied (NFS3ERR_ACCES); the server does not let this user read the \
                 attributes of the export's root"
            ),
            STATUS_IO_ERROR => write!(
                formatter,
                "the server reported an I/O error (NFS3ERR_IO); check the server's log"
            ),
            STATUS_STALE_HANDLE => write!(
                formatter,
                "the file handle is stale (NFS3ERR_STALE); the export has changed on the \
                 server, so restart nfspulse to look it up again"
            ),
            STATUS_BAD_HANDLE => write!(
                formatter,
                "the server does not accept the file handle (NFS3ERR_BADHANDLE); this endpoint \
                 may belong to a different server than the one that issued the handle"
            ),
            STATUS_SERVER_FAULT => write!(
                formatter,
                "the server failed internally (NFS3ERR_SERVERFAULT); check the server's log"
            ),
            STATUS_TRY_LATER => write!(
                formatter,
                "the server could not answer in time and asks to try again (NFS3ERR_JUKEBOX)"
            ),
            status => write!(formatter, "the server returned NFS status {status}"),
        }
    }
}

/// Why the results of an NFS call could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nfs3Error {
    /// The results were not encoded as RFC 1813 describes.
    Malformed(XdrError),
    /// The attributes name a kind of object that NFS version 3 does not have.
    UnknownFileType {
        /// The value found where a file type was expected.
        value: u32,
    },
}

impl fmt::Display for Nfs3Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Nfs3Error::Malformed(error) => write!(formatter, "malformed NFS reply: {error}"),
            Nfs3Error::UnknownFileType { value } => write!(
                formatter,
                "malformed NFS reply: {value} is not a file type of NFS version 3"
            ),
        }
    }
}

impl Error for Nfs3Error {}

impl From<XdrError> for Nfs3Error {
    fn from(error: XdrError) -> Self {
        Nfs3Error::Malformed(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The results of a successful GETATTR on a directory, written out by
    /// hand from RFC 1813 sections 3.3.1 and 2.6.
    #[rustfmt::skip]
    const GETATTR_RESULT_BYTES: [u8; 88] = [
        0x00, 0x00, 0x00, 0x00, // status: NFS3_OK
        0x00, 0x00, 0x00, 0x02, // type: NF3DIR
        0x00, 0x00, 0x01, 0xed, // mode: 0755
        0x00, 0x00, 0x00, 0x03, // nlink: 3
        0x00, 0x00, 0x03, 0xe8, // uid: 1000
        0x00, 0x00, 0x00, 0x64, // gid: 100
        0x00, 0x00, 0x00, 0x00, // size, high half
        0x00, 0x00, 0x10, 0x00, // size, low half: 4096
        0x00, 0x00, 0x00, 0x00, // used, high half
        0x00, 0x00, 0x20, 0x00, // used, low half: 8192
        0x00, 0x00, 0x00, 0x08, // rdev.specdata1: 8
        0x00, 0x00, 0x00, 0x09, // rdev.specdata2: 9
        0x00, 0x00, 0x00, 0x0a, // fsid, high half
        0x00, 0x00, 0x00, 0x0b, // fsid, low half
        0x00, 0x00, 0x00, 0x00, // fileid, high half
        0x00, 0x00, 0x00, 0x02, // fileid, low half: 2
        0x65, 0x00, 0x00, 0x01, // atime.seconds
        0x00, 0x00, 0x00, 0x05, // atime.nseconds: 5
        0x65, 0x00, 0x00, 0x02, // mtime.seconds
        0x00, 0x00, 0x00, 0x06, // mtime.nseconds: 6
        0x65, 0x00, 0x00, 0x03, // ctime.seconds
        0x00, 0x00, 0x00, 0x07, // ctime.nseconds: 7
    ];

    #[test]
    fn null_addresses_procedure_zero_of_nfs_version_three() {
        assert_eq!(
            NULL,
            Procedure {
                program: 100_003,
                version: 3,
                number: 0
            }
        );
    }

    #[test]
    fn getattr_addresses_procedure_one_of_nfs_version_three() {
        assert_eq!(
            GETATTR,
            Procedure {
                program: 100_003,
                version: 3,
                number: 1
            }
        );
    }

    #[test]
    fn null_result_must_be_empty() {
        assert_eq!(decode_null_result(&[]), Ok(()));
        assert_eq!(
            decode_null_result(&[0, 0, 0, 0]),
            Err(Nfs3Error::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }

    #[test]
    fn file_handle_holds_up_to_64_bytes() {
        assert_eq!(FileHandle::try_new(&[7; 64]).unwrap().as_bytes(), [7; 64]);
        assert_eq!(FileHandle::try_new(&[]).unwrap().as_bytes(), [0u8; 0]);
        assert_eq!(
            FileHandle::try_new(&[7; 65]),
            Err(FileHandleTooLong { length: 65 })
        );
    }

    #[test]
    fn encodes_getattr_arguments_as_one_padded_file_handle() {
        let handle = FileHandle::try_new(&[0xa1, 0xa2, 0xa3, 0xa4, 0xa5]).unwrap();
        #[rustfmt::skip]
        let expected = [
            0x00, 0x00, 0x00, 0x05, // object: length of the file handle
            0xa1, 0xa2, 0xa3, 0xa4, // object: the handle's bytes
            0xa5,                   // object: the handle's last byte
            0x00, 0x00, 0x00,       // padding to a multiple of four bytes
        ];
        assert_eq!(encode_getattr_arguments(&handle), expected);
    }

    #[test]
    fn decodes_the_attributes_of_a_directory() {
        let Ok(GetattrOutcome::Attributes(attributes)) =
            decode_getattr_result(&GETATTR_RESULT_BYTES)
        else {
            panic!("the bytes are a well-formed answer with attributes");
        };
        assert_eq!(
            attributes,
            FileAttributes {
                file_type: FileType::Directory,
                mode: 0o755,
                link_count: 3,
                uid: 1000,
                gid: 100,
                size: 4096,
                used: 8192,
                special_data_1: 8,
                special_data_2: 9,
                file_system_id: 0x0000_000a_0000_000b,
                file_id: 2,
                access_time: NfsTime {
                    seconds: 0x6500_0001,
                    nanoseconds: 5
                },
                modify_time: NfsTime {
                    seconds: 0x6500_0002,
                    nanoseconds: 6
                },
                change_time: NfsTime {
                    seconds: 0x6500_0003,
                    nanoseconds: 7
                },
            }
        );
    }

    #[test]
    fn decodes_an_error_status_without_attributes() {
        #[rustfmt::skip]
        let stale = [
            0x00, 0x00, 0x00, 0x46, // status: NFS3ERR_STALE (70)
        ];
        assert_eq!(
            decode_getattr_result(&stale),
            Ok(GetattrOutcome::Failed(NfsStatus(70)))
        );
    }

    #[test]
    fn a_status_from_the_rfc_is_shown_with_its_name() {
        assert!(NfsStatus(70).to_string().contains("NFS3ERR_STALE"));
    }

    #[test]
    fn an_unknown_status_is_shown_as_its_number() {
        assert!(NfsStatus(12345).to_string().contains("12345"));
    }

    #[test]
    fn rejects_getattr_results_cut_short_at_any_length() {
        for length in 0..GETATTR_RESULT_BYTES.len() {
            let result = decode_getattr_result(&GETATTR_RESULT_BYTES[..length]);
            assert!(
                matches!(
                    result,
                    Err(Nfs3Error::Malformed(XdrError::Truncated { .. }))
                ),
                "a result cut to {length} bytes decoded as {result:?}"
            );
        }
    }

    #[test]
    fn rejects_bytes_after_the_attributes() {
        let mut too_long = GETATTR_RESULT_BYTES.to_vec();
        too_long.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(
            decode_getattr_result(&too_long),
            Err(Nfs3Error::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }

    #[test]
    fn rejects_bytes_after_an_error_status() {
        #[rustfmt::skip]
        let padded_error = [
            0x00, 0x00, 0x00, 0x46, // status: NFS3ERR_STALE (70)
            0x00, 0x00, 0x00, 0x00, // four bytes that have no business here
        ];
        assert_eq!(
            decode_getattr_result(&padded_error),
            Err(Nfs3Error::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }

    #[test]
    fn decodes_each_file_type_of_the_rfc() {
        // The numbers are those of `ftype3` in RFC 1813 section 2.6.
        let cases = [
            (1, FileType::Regular),
            (2, FileType::Directory),
            (3, FileType::BlockDevice),
            (4, FileType::CharacterDevice),
            (5, FileType::SymbolicLink),
            (6, FileType::Socket),
            (7, FileType::Fifo),
        ];
        for (value, expected) in cases {
            assert_eq!(decode_file_type(value), Ok(expected), "ftype3 {value}");
        }
    }

    #[test]
    fn rejects_a_file_type_outside_the_enumeration() {
        for bad_type in [0u8, 8] {
            let mut corrupt = GETATTR_RESULT_BYTES;
            corrupt[7] = bad_type; // the low byte of type
            assert_eq!(
                decode_getattr_result(&corrupt),
                Err(Nfs3Error::UnknownFileType {
                    value: u32::from(bad_type)
                })
            );
        }
    }
}
