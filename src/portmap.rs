//! The one port mapper procedure that nfspulse calls, from RFC 1833.
//!
//! NFS has a fixed port, but the MOUNT service does not: a server may put it
//! on any port and registers that port with its port mapper. Before nfspulse
//! can ask the MOUNT service for an export's file handle, it asks the port
//! mapper where the MOUNT service listens.
//!
//! This module speaks version 2 of the protocol, which knows only IPv4-style
//! port numbers. That is enough to learn a TCP port, but some servers answer
//! version 2 over IPv4 only. For an IPv6 target the user may have to give the
//! port with `--mount-port` instead.

use std::error::Error;
use std::fmt;

use crate::rpc::Procedure;
use crate::xdr::{XdrError, XdrReader, XdrWriter};

/// The TCP port every port mapper listens on (RFC 1833 section 3.1,
/// `PMAP_PORT`).
pub const PORT: u16 = 111;

/// The RPC program number of the port mapper (RFC 1833 section 3.1,
/// `PMAP_PROG`).
const PORTMAP_PROGRAM: u32 = 100_000;
/// The protocol version this module speaks (RFC 1833 section 3.1,
/// `PMAP_VERS`).
const PORTMAP_VERSION: u32 = 2;
/// Procedure number of `PMAPPROC_GETPORT` (RFC 1833 section 3.1).
const PROCEDURE_GETPORT: u32 = 3;

/// The `prot` value for TCP (RFC 1833 section 3.1, `IPPROTO_TCP`).
const PROTOCOL_TCP: u32 = 6;

/// `PMAPPROC_GETPORT` (RFC 1833 section 3.2): given a program, a version and
/// a transport protocol, returns the port on which that program listens.
pub const GETPORT: Procedure = Procedure {
    program: PORTMAP_PROGRAM,
    version: PORTMAP_VERSION,
    number: PROCEDURE_GETPORT,
};

/// Encodes the arguments of a GETPORT call that asks for the TCP port of
/// `version` of `program`.
// RFC 1833 section 3.1: the argument is a `mapping`: `prog`, `vers`, `prot`,
// `port`. RFC 1833 section 3.2: GETPORT ignores `port`.
pub fn encode_getport_arguments(program: u32, version: u32) -> Vec<u8> {
    let mut arguments = XdrWriter::new();
    arguments.write_u32(program);
    arguments.write_u32(version);
    arguments.write_u32(PROTOCOL_TCP);
    // The port is what the call asks for. The field is ignored and sent as
    // zero.
    arguments.write_u32(0);
    arguments.into_bytes()
}

/// Decodes the results of a GETPORT call. Returns the port, or `None` if the
/// program is not registered with the port mapper.
///
/// # Errors
///
/// Returns a [`PortmapError`] if the results are not one unsigned integer, or
/// if that integer is too large to be a port.
// RFC 1833 section 3.1: the result is one `unsigned int`. RFC 1833 section
// 3.2: "A port value of zeros means the program has not been registered."
pub fn decode_getport_result(results: &[u8]) -> Result<Option<u16>, PortmapError> {
    let mut reader = XdrReader::new(results);
    let value = reader.read_u32()?;
    reader.finish()?;
    match u16::try_from(value) {
        Ok(0) => Ok(None),
        Ok(port) => Ok(Some(port)),
        Err(_) => Err(PortmapError::NotAPort { value }),
    }
}

/// Why the results of a GETPORT call could not be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortmapError {
    /// The results were not encoded as RFC 1833 describes.
    Malformed(XdrError),
    /// The port mapper named a port above 65535.
    NotAPort {
        /// The value found where a port was expected.
        value: u32,
    },
}

impl fmt::Display for PortmapError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PortmapError::Malformed(error) => {
                write!(formatter, "malformed port mapper reply: {error}")
            }
            PortmapError::NotAPort { value } => write!(
                formatter,
                "malformed port mapper reply: {value} is not a TCP port"
            ),
        }
    }
}

impl Error for PortmapError {}

impl From<XdrError> for PortmapError {
    fn from(error: XdrError) -> Self {
        PortmapError::Malformed(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn getport_addresses_procedure_three_of_port_mapper_version_two() {
        assert_eq!(
            GETPORT,
            Procedure {
                program: 100_000,
                version: 2,
                number: 3
            }
        );
    }

    #[test]
    fn encodes_a_question_for_the_tcp_port_of_mount_version_three() {
        #[rustfmt::skip]
        let expected = [
            0x00, 0x01, 0x86, 0xa5, // prog: 100005, the MOUNT program
            0x00, 0x00, 0x00, 0x03, // vers: 3
            0x00, 0x00, 0x00, 0x06, // prot: IPPROTO_TCP
            0x00, 0x00, 0x00, 0x00, // port: ignored by GETPORT
        ];
        assert_eq!(encode_getport_arguments(100_005, 3), expected);
    }

    #[test]
    fn decodes_a_port() {
        #[rustfmt::skip]
        let port_20048 = [
            0x00, 0x00, 0x4e, 0x50, // port: 20048
        ];
        assert_eq!(decode_getport_result(&port_20048), Ok(Some(20048)));
    }

    #[test]
    fn decodes_port_zero_as_not_registered() {
        #[rustfmt::skip]
        let not_registered = [
            0x00, 0x00, 0x00, 0x00, // port: 0, the program is not registered
        ];
        assert_eq!(decode_getport_result(&not_registered), Ok(None));
    }

    #[test]
    fn rejects_a_value_too_large_for_a_port() {
        #[rustfmt::skip]
        let too_large = [
            0x00, 0x01, 0x00, 0x00, // port: 65536
        ];
        assert_eq!(
            decode_getport_result(&too_large),
            Err(PortmapError::NotAPort { value: 65536 })
        );
    }

    #[test]
    fn rejects_truncated_and_oversized_results() {
        assert_eq!(
            decode_getport_result(&[0x00, 0x00, 0x4e]),
            Err(PortmapError::Malformed(XdrError::Truncated {
                needed: 4,
                available: 3
            }))
        );
        assert_eq!(
            decode_getport_result(&[0, 0, 0x4e, 0x50, 0, 0, 0, 0]),
            Err(PortmapError::Malformed(XdrError::TrailingBytes {
                count: 4
            }))
        );
    }
}
