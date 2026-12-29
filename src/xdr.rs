//! XDR, the External Data Representation defined in RFC 4506.
//!
//! Every ONC RPC message is a sequence of XDR items. Each item occupies a
//! multiple of four bytes, and integers are big-endian. [`XdrWriter`] builds
//! such a sequence and [`XdrReader`] takes one apart.
//!
//! The reader treats its input as untrusted. It checks every length against a
//! limit chosen by the caller and against the bytes that are really there, and
//! it hands out borrowed slices instead of allocating. Bad input produces an
//! [`XdrError`], never a panic.
//!
//! Only the item kinds that nfspulse needs are implemented.

use std::error::Error;
use std::fmt;

/// Size in bytes of the basic XDR block (RFC 4506 section 3). Every item is
/// padded with zero bytes to a multiple of this size.
const BLOCK_SIZE: usize = 4;

/// Builds a sequence of XDR items in memory.
#[derive(Debug, Default)]
pub struct XdrWriter {
    bytes: Vec<u8>,
}

impl XdrWriter {
    /// Creates an empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an unsigned 32-bit integer (RFC 4506 section 4.2), which is
    /// four bytes with the most significant byte first.
    pub fn write_u32(&mut self, value: u32) {
        self.bytes.extend_from_slice(&value.to_be_bytes());
    }

    /// Appends variable-length opaque data (RFC 4506 section 4.10): the length
    /// as an unsigned integer, the bytes, then zero bytes up to the next
    /// multiple of four.
    ///
    /// # Panics
    ///
    /// Panics if `data` is longer than `u32::MAX` bytes. No caller can reach
    /// that, because every field nfspulse sends has a protocol limit of at
    /// most a few kilobytes that is checked before encoding.
    pub fn write_opaque(&mut self, data: &[u8]) {
        let length = u32::try_from(data.len())
            .expect("every opaque field is checked against a small protocol limit first");
        self.write_u32(length);
        self.bytes.extend_from_slice(data);
        let padded_length = data.len().next_multiple_of(BLOCK_SIZE);
        let padding = padded_length - data.len();
        self.bytes.resize(self.bytes.len() + padding, 0);
    }

    /// Appends a string (RFC 4506 section 4.11). On the wire a string is
    /// identical to variable-length opaque data.
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`XdrWriter::write_opaque`].
    pub fn write_string(&mut self, text: &str) {
        self.write_opaque(text.as_bytes());
    }

    /// Appends items that are already XDR encoded, such as the arguments of a
    /// procedure built by another writer.
    pub fn write_encoded(&mut self, items: &[u8]) {
        self.bytes.extend_from_slice(items);
    }

    /// Returns the encoded bytes.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// Reads XDR items from the front of a byte slice.
///
/// Each `read_` method consumes one item. After an error the reader's position
/// is unspecified, so the caller should give up on the message.
#[derive(Debug, Clone)]
pub struct XdrReader<'input> {
    remaining: &'input [u8],
}

impl<'input> XdrReader<'input> {
    /// Creates a reader positioned at the start of `input`.
    pub fn new(input: &'input [u8]) -> Self {
        Self { remaining: input }
    }

    /// Reads an unsigned 32-bit integer (RFC 4506 section 4.2).
    ///
    /// # Errors
    ///
    /// Returns [`XdrError::Truncated`] if fewer than four bytes remain.
    pub fn read_u32(&mut self) -> Result<u32, XdrError> {
        let Some((value, rest)) = self.remaining.split_first_chunk::<4>() else {
            return Err(self.truncated(4));
        };
        self.remaining = rest;
        Ok(u32::from_be_bytes(*value))
    }

    /// Reads an unsigned 64-bit integer, which XDR calls an unsigned hyper
    /// (RFC 4506 section 4.5).
    ///
    /// # Errors
    ///
    /// Returns [`XdrError::Truncated`] if fewer than eight bytes remain.
    pub fn read_u64(&mut self) -> Result<u64, XdrError> {
        let Some((value, rest)) = self.remaining.split_first_chunk::<8>() else {
            return Err(self.truncated(8));
        };
        self.remaining = rest;
        Ok(u64::from_be_bytes(*value))
    }

    /// Reads variable-length opaque data (RFC 4506 section 4.10) and returns
    /// the bytes without their padding.
    ///
    /// The length is checked against `maximum_length` before anything else, so
    /// a hostile length field cannot make the caller allocate or scan a large
    /// buffer. The padding bytes must be present but their value is ignored,
    /// because a nonzero pad byte is harmless.
    ///
    /// # Errors
    ///
    /// Returns [`XdrError::TooLong`] if the length field exceeds
    /// `maximum_length`, and [`XdrError::Truncated`] if the data or its
    /// padding is cut short.
    pub fn read_opaque(&mut self, maximum_length: usize) -> Result<&'input [u8], XdrError> {
        let length = length_from_wire(self.read_u32()?);
        if length > maximum_length {
            return Err(XdrError::TooLong {
                length,
                maximum: maximum_length,
            });
        }
        let Some(padded_length) = length.checked_next_multiple_of(BLOCK_SIZE) else {
            return Err(self.truncated(length));
        };
        if self.remaining.len() < padded_length {
            return Err(self.truncated(padded_length));
        }
        let (data_and_padding, rest) = self.remaining.split_at(padded_length);
        self.remaining = rest;
        Ok(&data_and_padding[..length])
    }

    /// Returns the bytes that have not been read yet.
    pub fn remaining(&self) -> &'input [u8] {
        self.remaining
    }

    /// Checks that every byte has been read.
    ///
    /// # Errors
    ///
    /// Returns [`XdrError::TrailingBytes`] if any bytes are left, which means
    /// the message is not of the type the caller decoded it as.
    pub fn finish(self) -> Result<(), XdrError> {
        if self.remaining.is_empty() {
            Ok(())
        } else {
            Err(XdrError::TrailingBytes {
                count: self.remaining.len(),
            })
        }
    }

    fn truncated(&self, needed: usize) -> XdrError {
        XdrError::Truncated {
            needed,
            available: self.remaining.len(),
        }
    }
}

/// Converts a length field from the wire into a `usize`.
///
/// A value that does not fit, which can only happen on a 16-bit target,
/// becomes `usize::MAX` so that the caller's limit check rejects it.
fn length_from_wire(length: u32) -> usize {
    usize::try_from(length).unwrap_or(usize::MAX)
}

/// Why a sequence of bytes could not be read as XDR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XdrError {
    /// The input ended in the middle of an item.
    Truncated {
        /// Bytes the item needed.
        needed: usize,
        /// Bytes that were left.
        available: usize,
    },
    /// A length field was larger than the protocol allows for that item.
    TooLong {
        /// The length field that was received.
        length: usize,
        /// The largest length the protocol allows.
        maximum: usize,
    },
    /// Bytes were left over after the last item of the message.
    TrailingBytes {
        /// Number of unexpected bytes.
        count: usize,
    },
}

impl fmt::Display for XdrError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            XdrError::Truncated { needed, available } => write!(
                formatter,
                "the message ends early: an item needs {needed} bytes but only {available} remain"
            ),
            XdrError::TooLong { length, maximum } => write!(
                formatter,
                "a field claims {length} bytes but the protocol allows at most {maximum}"
            ),
            XdrError::TrailingBytes { count } => {
                write!(
                    formatter,
                    "the message has {count} unexpected bytes after its last field"
                )
            }
        }
    }
}

impl Error for XdrError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_u32_most_significant_byte_first() {
        let mut writer = XdrWriter::new();
        writer.write_u32(0x0102_0304);
        assert_eq!(writer.into_bytes(), [0x01, 0x02, 0x03, 0x04]);
    }

    #[test]
    fn writes_opaque_with_length_and_zero_padding() {
        let mut writer = XdrWriter::new();
        writer.write_opaque(&[0xaa, 0xbb, 0xcc, 0xdd, 0xee]);
        #[rustfmt::skip]
        let expected = [
            0x00, 0x00, 0x00, 0x05, // length = 5
            0xaa, 0xbb, 0xcc, 0xdd, // data bytes 0 to 3
            0xee, 0x00, 0x00, 0x00, // data byte 4, then 3 bytes of padding
        ];
        assert_eq!(writer.into_bytes(), expected);
    }

    #[test]
    fn writes_opaque_without_padding_when_length_is_a_multiple_of_four() {
        let mut writer = XdrWriter::new();
        writer.write_opaque(&[1, 2, 3, 4]);
        assert_eq!(writer.into_bytes(), [0, 0, 0, 4, 1, 2, 3, 4]);
    }

    #[test]
    fn writes_empty_opaque_as_a_zero_length() {
        let mut writer = XdrWriter::new();
        writer.write_opaque(&[]);
        assert_eq!(writer.into_bytes(), [0, 0, 0, 0]);
    }

    #[test]
    fn writes_string_like_opaque() {
        let mut writer = XdrWriter::new();
        writer.write_string("/data");
        #[rustfmt::skip]
        let expected = [
            0x00, 0x00, 0x00, 0x05, // length = 5
            b'/', b'd', b'a', b't', // "/dat"
            b'a', 0x00, 0x00, 0x00, // "a", then 3 bytes of padding
        ];
        assert_eq!(writer.into_bytes(), expected);
    }

    #[test]
    fn reads_integers_in_order() {
        #[rustfmt::skip]
        let input = [
            0x00, 0x00, 0x01, 0x00,                         // u32 = 256
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x02, // u64 = 2^32 + 2
        ];
        let mut reader = XdrReader::new(&input);
        assert_eq!(reader.read_u32(), Ok(256));
        assert_eq!(reader.read_u64(), Ok((1 << 32) + 2));
        assert_eq!(reader.finish(), Ok(()));
    }

    #[test]
    fn reads_opaque_and_skips_its_padding() {
        #[rustfmt::skip]
        let input = [
            0x00, 0x00, 0x00, 0x03, // length = 3
            0x0a, 0x0b, 0x0c, 0x00, // 3 data bytes, 1 byte of padding
            0x00, 0x00, 0x00, 0x07, // a following u32 = 7
        ];
        let mut reader = XdrReader::new(&input);
        assert_eq!(reader.read_opaque(16), Ok(&[0x0a, 0x0b, 0x0c][..]));
        assert_eq!(reader.read_u32(), Ok(7));
    }

    #[test]
    fn rejects_truncated_integers() {
        let mut reader = XdrReader::new(&[0x00, 0x00, 0x01]);
        assert_eq!(
            reader.read_u32(),
            Err(XdrError::Truncated {
                needed: 4,
                available: 3
            })
        );
        let mut reader = XdrReader::new(&[0; 7]);
        assert_eq!(
            reader.read_u64(),
            Err(XdrError::Truncated {
                needed: 8,
                available: 7
            })
        );
    }

    #[test]
    fn rejects_opaque_longer_than_the_limit_before_looking_at_the_data() {
        // The length field claims 4 GiB. No data follows, and none is needed
        // to reject it.
        let mut reader = XdrReader::new(&[0xff, 0xff, 0xff, 0xff]);
        assert_eq!(
            reader.read_opaque(64),
            Err(XdrError::TooLong {
                length: 0xffff_ffff,
                maximum: 64
            })
        );
    }

    #[test]
    fn rejects_opaque_with_missing_data() {
        // Length 8, but only 4 data bytes follow.
        let mut reader = XdrReader::new(&[0, 0, 0, 8, 1, 2, 3, 4]);
        assert_eq!(
            reader.read_opaque(64),
            Err(XdrError::Truncated {
                needed: 8,
                available: 4
            })
        );
    }

    #[test]
    fn rejects_opaque_with_missing_padding() {
        // Length 5 needs 3 bytes of padding, but only 1 is present.
        let mut reader = XdrReader::new(&[0, 0, 0, 5, 1, 2, 3, 4, 5, 0]);
        assert_eq!(
            reader.read_opaque(64),
            Err(XdrError::Truncated {
                needed: 8,
                available: 6
            })
        );
    }

    #[test]
    fn finish_reports_trailing_bytes() {
        let mut reader = XdrReader::new(&[0, 0, 0, 1, 9, 9]);
        assert_eq!(reader.read_u32(), Ok(1));
        assert_eq!(reader.finish(), Err(XdrError::TrailingBytes { count: 2 }));
    }

    #[test]
    fn a_written_opaque_reads_back_for_every_padding_length() {
        for length in 0..=9usize {
            let data: Vec<u8> = (0..length).map(|index| index as u8 + 1).collect();
            let mut writer = XdrWriter::new();
            writer.write_opaque(&data);
            let bytes = writer.into_bytes();
            assert_eq!(bytes.len() % BLOCK_SIZE, 0, "length {length} is not padded");
            let mut reader = XdrReader::new(&bytes);
            assert_eq!(reader.read_opaque(16), Ok(&data[..]));
            assert_eq!(reader.finish(), Ok(()));
        }
    }
}
