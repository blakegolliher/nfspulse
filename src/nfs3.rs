//! The two NFS version 3 procedures that nfspulse calls, from RFC 1813.
//!
//! Both are read-only and change nothing on the server. NULL does no work at
//! all, so its latency is the cost of a round trip through the server's RPC
//! layer.

use std::error::Error;
use std::fmt;

use crate::rpc::Procedure;
use crate::xdr::{XdrError, XdrReader};

/// The TCP port NFS servers listen on.
pub const DEFAULT_PORT: u16 = 2049;

/// The RPC program number of NFS (RFC 1813 section 3, `NFS_PROGRAM`).
const NFS_PROGRAM: u32 = 100_003;
/// The protocol version this module speaks (RFC 1813 section 3, `NFS_V3`).
const NFS_VERSION: u32 = 3;
/// Procedure number of `NFSPROC3_NULL` (RFC 1813 section 3.3.0).
const PROCEDURE_NULL: u32 = 0;

/// `NFSPROC3_NULL` (RFC 1813 section 3.3.0): takes nothing, returns nothing.
pub const NULL: Procedure = Procedure {
    program: NFS_PROGRAM,
    version: NFS_VERSION,
    number: PROCEDURE_NULL,
};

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

/// Why the results of an NFS call could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nfs3Error {
    /// The results were not encoded as RFC 1813 describes.
    Malformed(XdrError),
}

impl fmt::Display for Nfs3Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Nfs3Error::Malformed(error) => write!(formatter, "malformed NFS reply: {error}"),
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
    fn null_result_must_be_empty() {
        assert_eq!(decode_null_result(&[]), Ok(()));
        assert_eq!(
            decode_null_result(&[0, 0, 0, 0]),
            Err(Nfs3Error::Malformed(XdrError::TrailingBytes { count: 4 }))
        );
    }
}
