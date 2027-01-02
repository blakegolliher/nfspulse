//! Writes test vectors from the Rust reference's port mapper, MOUNT and NFS
//! code as a Blood test file.
//!
//! It does for the three protocols of an export what `refvectors` does for
//! RPC: the reference's own encoders and decoders run on inputs from a fixed
//! seed, many of them damaged, and the Blood implementation must answer the
//! same, byte for byte and word for word.
//!
//! ```text
//! exportvectors > ../src/export_vectors_tests.blood
//! ```
//!
//! `scripts/check-reference-vectors.sh` tells a stale file from a current
//! one.

use std::fmt::Write as _;

use nfspulse::mount::{self, ExportPath, MntOutcome, MountStatus};
use nfspulse::nfs3::{self, FileHandle, GetattrOutcome};
use nfspulse::portmap;

/// Vectors per Blood test.
const VECTORS_PER_TEST: usize = 25;

const ARGUMENT_VECTORS: usize = 50;
const RESULT_VECTORS: usize = 100;

/// A small generator of repeatable numbers (xorshift64).
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn roll(&mut self, sides: u64) -> u64 {
        self.next() % sides
    }

    /// A 32-bit word that is often small, as lengths and discriminants are,
    /// and sometimes anything.
    fn word(&mut self) -> u32 {
        match self.roll(4) {
            0 => self.next() as u32,
            1 => 0xffff_ffff - self.roll(3) as u32,
            _ => self.roll(8) as u32,
        }
    }

    fn bytes(&mut self, count: usize) -> Vec<u8> {
        (0..count).map(|_| self.next() as u8).collect()
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a string cannot fail");
    }
    text
}

/// A Blood string literal for `text`.
fn literal(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn words(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_be_bytes())
        .collect()
}

/// An opaque of `length` bytes as XDR writes it: its length, its bytes, and
/// zeros up to a multiple of four.
fn opaque(dice: &mut Dice, length: usize) -> Vec<u8> {
    let mut bytes = words(&[length as u32]);
    bytes.extend(dice.bytes(length));
    bytes.extend(std::iter::repeat_n(0, (4 - length % 4) % 4));
    bytes
}

/// Damages results in one of the ways a broken server or network might.
fn damage(dice: &mut Dice, mut results: Vec<u8>) -> Vec<u8> {
    match dice.roll(8) {
        // Left as they are.
        0..=2 => {}
        // Cut short.
        3 | 4 => {
            let keep = dice.roll(results.len() as u64 + 1) as usize;
            results.truncate(keep);
        }
        // One word replaced.
        5 | 6 => {
            if results.len() >= 4 {
                let at = 4 * dice.roll((results.len() / 4) as u64) as usize;
                results[at..at + 4].copy_from_slice(&dice.word().to_be_bytes());
            }
        }
        // Bytes added at the end.
        _ => {
            for _ in 0..(1 + dice.roll(6)) {
                results.push(dice.next() as u8);
            }
        }
    }
    results
}

fn getport_rendering(results: &[u8]) -> String {
    match portmap::decode_getport_result(results) {
        Ok(Some(port)) => format!("port {port}"),
        Ok(None) => "not registered".to_string(),
        Err(error) => format!("error: {error}"),
    }
}

fn mnt_rendering(results: &[u8]) -> String {
    match mount::decode_mnt_result(results) {
        Ok(MntOutcome::Granted(handle)) => format!("handle {}", hex(handle.as_bytes())),
        Ok(MntOutcome::Refused(status)) => refusal_rendering(status),
        Err(error) => format!("error: {error}"),
    }
}

fn refusal_rendering(status: MountStatus) -> String {
    format!(
        "refused: {status} [about who is asking: {}]",
        status.is_access_error()
    )
}

fn getattr_rendering(results: &[u8]) -> String {
    match nfs3::decode_getattr_result(results) {
        Ok(GetattrOutcome::Attributes(_)) => "attributes".to_string(),
        Ok(GetattrOutcome::Failed(status)) => format!("failed: {status}"),
        Err(error) => format!("error: {error}"),
    }
}

fn argument_vectors(dice: &mut Dice, out: &mut String) {
    let mut lines = Vec::new();
    for _ in 0..ARGUMENT_VECTORS {
        let (program, version) = (dice.word(), dice.word());
        lines.push(format!(
            "    getport_arguments({program}, {version}, \"{}\")",
            hex(&portmap::encode_getport_arguments(program, version))
        ));

        // Every length around a multiple of four, and the longest path.
        let length = match dice.roll(8) {
            0 => 1024,
            1 => 1023,
            _ => 1 + dice.roll(40) as usize,
        };
        let text: String = (0..length)
            .map(|at| {
                if at == 0 {
                    '/'
                } else {
                    char::from(b'a' + dice.roll(26) as u8)
                }
            })
            .collect();
        let path = ExportPath::try_new(&text).expect("the path is within the limit");
        lines.push(format!(
            "    path_argument({}, \"{}\")",
            literal(&text),
            hex(&mount::encode_path_argument(&path))
        ));

        let length = [0, 1, 4, 28, 32, 63, 64][dice.roll(7) as usize];
        let bytes = dice.bytes(length);
        let handle = FileHandle::try_new(&bytes).expect("the handle is within the limit");
        lines.push(format!(
            "    getattr_arguments(\"{}\", \"{}\")",
            hex(&bytes),
            hex(&nfs3::encode_getattr_arguments(&handle))
        ));
    }
    tests(out, "arguments are the reference's", &lines);
}

fn result_vectors(dice: &mut Dice, out: &mut String) {
    let mut lines = Vec::new();
    for _ in 0..RESULT_VECTORS {
        // A port, none, the last port, one beyond, or anything.
        let port = [0, 1, 2049, 20_048, 65_535, 65_536, dice.word()][dice.roll(7) as usize];
        let results = damage(dice, words(&[port]));
        lines.push(format!(
            "    getport(\"{}\", {})",
            hex(&results),
            literal(&getport_rendering(&results))
        ));
    }
    tests(out, "a GETPORT result is read as the reference reads it", &lines);

    lines.clear();
    // Every status that RFC 1813 gives an MNT, and a few that it does not.
    for status in [
        0, 1, 2, 3, 5, 13, 20, 22, 63, 70, 10_001, 10_004, 10_006, 99,
    ] {
        let results = words(&[status]);
        lines.push(format!(
            "    mnt(\"{}\", {})",
            hex(&results),
            literal(&mnt_rendering(&results))
        ));
    }
    for _ in 0..RESULT_VECTORS {
        // A handle of every length up to two beyond the limit, and a list of
        // flavors.
        let length = match dice.roll(6) {
            0 => 0,
            1 => 64,
            2 => 65 + dice.roll(2) as usize,
            _ => 1 + dice.roll(63) as usize,
        };
        let mut results = words(&[0]);
        results.extend(opaque(dice, length));
        let flavors = dice.roll(4) as u32;
        results.extend(words(&[flavors]));
        for _ in 0..flavors {
            results.extend(words(&[dice.word()]));
        }
        let results = damage(dice, results);
        lines.push(format!(
            "    mnt(\"{}\", {})",
            hex(&results),
            literal(&mnt_rendering(&results))
        ));
    }
    tests(out, "an MNT result is read as the reference reads it", &lines);

    lines.clear();
    for status in [
        1, 2, 5, 13, 20, 22, 63, 70, 10_001, 10_004, 10_006, 10_008, 99,
    ] {
        let results = words(&[status]);
        lines.push(format!(
            "    getattr(\"{}\", {})",
            hex(&results),
            literal(&getattr_rendering(&results))
        ));
    }
    for _ in 0..RESULT_VECTORS {
        // A status of success, a file type that exists or one that is next to
        // those that do, and the 80 bytes after it.
        let mut results = words(&[0, dice.roll(10) as u32]);
        results.extend(dice.bytes(80));
        let results = damage(dice, results);
        lines.push(format!(
            "    getattr(\"{}\", {})",
            hex(&results),
            literal(&getattr_rendering(&results))
        ));
    }
    tests(
        out,
        "a GETATTR result is read as the reference reads it",
        &lines,
    );
}

/// The paths that the reference refuses, in its words.
fn refused_paths(out: &mut String) {
    let lines: Vec<String> = [0usize, 1025, 4096]
        .iter()
        .map(|&length| {
            let error = ExportPath::try_new(&"x".repeat(length))
                .expect_err("the path is empty or beyond the limit");
            format!(
                "    refused_path({length}, {})",
                literal(&error.to_string())
            )
        })
        .collect();
    tests(
        out,
        "a path that the reference refuses is refused in its words",
        &lines,
    );
}

/// Writes `lines` as Blood tests of at most `VECTORS_PER_TEST` lines each.
fn tests(out: &mut String, name: &str, lines: &[String]) {
    for (number, chunk) in lines.chunks(VECTORS_PER_TEST).enumerate() {
        writeln!(out, "\ntest \"{name}, vectors {}\" {{", number + 1).expect("string");
        for line in chunk {
            out.push_str(line);
            out.push('\n');
        }
        out.push_str("}\n");
    }
}

const HEADER: &str = r#"/// Test vectors from the Rust reference's own port mapper, MOUNT and NFS code.
///
/// GENERATED: do not edit. `harness/src/bin/exportvectors.rs` writes this file by running the
/// reference's encoders and decoders on inputs from a fixed seed.
/// `scripts/check-reference-vectors.sh` writes it again and fails if it differs.
///
/// The tests beside the three files are written from the RFCs. These add what the reference does
/// with a few hundred inputs, many of them damaged.
namespace nfspulse.export_vectors

priv fn bytes_of(text: str) -> Vec<u8> {
    std.enc.hex_decode_vec(text) ?? []
}

priv fn getport_arguments(program: u32, version: u32, expected: str) needs { std.test.Asserts } {
    let out = std.bytes.Bytes.new()
    nfspulse.portmap.put_getport_arguments(mut out, program, version)
    assert std.enc.hex_str(out.view_of()) == expected
}

priv fn path_argument(path: str, expected: str) needs { std.test.Asserts } {
    let written = try {
        let out = std.bytes.Bytes.new()
        nfspulse.mount.put_path_argument(mut out, nfspulse.mount.ExportPath.new(path)?)
        std.enc.hex_str(out.view_of())
    } catch { e => e.message() }
    assert written == expected
}

priv fn refused_path(length: u64, expected: str) needs { std.test.Asserts } {
    let said = try {
        let _ = nfspulse.mount.ExportPath.new("x".repeat(length))?
        "accepted"
    } catch { e => e.message() }
    assert said == expected
}

/// The handle's bytes go in as the opaque that MNT would send, since no other way makes a
/// handle.
priv fn getattr_arguments(handle: str, expected: str) needs { std.test.Asserts } {
    let written = try {
        let sent = std.bytes.Bytes.new()
        nfspulse.xdr.put_opaque(mut sent, bytes_of(handle))
        let reader = std.bytes.Reader.new(sent.view_of())
        let out = std.bytes.Bytes.new()
        nfspulse.nfs3.put_getattr_arguments(mut out, nfspulse.nfs3.FileHandle.read(mut reader)?)
        std.enc.hex_str(out.view_of())
    } catch { e => e.message() }
    assert written == expected
}

priv fn getport(results: str, expected: str) needs { std.test.Asserts } {
    let read = try {
        match nfspulse.portmap.getport_result(bytes_of(results))? {
            .Some(port) => "port $port",
            .None => "not registered",
        }
    } catch { e => "error: ${e.message()}" }
    assert read == expected
}

priv fn mnt(results: str, expected: str) needs { std.test.Asserts } {
    let read = try {
        match nfspulse.mount.mnt_result(bytes_of(results))? {
            .Handle { handle } => "handle ${handle_text(handle)}",
            .Refused { status } => "refused: ${status.message()} [about who is asking: ${status.is_access_error()}]",
        }
    } catch { e => "error: ${e.message()}" }
    assert read == expected
}

/// The bytes of a handle, as GETATTR sends them, without their length and the padding.
priv fn handle_text(handle: nfspulse.nfs3.FileHandle) -> str {
    let out = std.bytes.Bytes.new()
    nfspulse.nfs3.put_getattr_arguments(mut out, handle)
    std.enc.hex_str(out.view_range(4, 4 + handle.len()))
}

priv fn getattr(results: str, expected: str) needs { std.test.Asserts } {
    let read = try {
        match nfspulse.nfs3.check_getattr_result(bytes_of(results))? {
            .None => "attributes",
            .Some(status) => "failed: ${status.message()}",
        }
    } catch { e => "error: ${e.message()}" }
    assert read == expected
}
"#;

fn main() {
    let mut dice = Dice(0x6578_706f_7274_7631);
    let mut out = String::from(HEADER);
    argument_vectors(&mut dice, &mut out);
    refused_paths(&mut out);
    result_vectors(&mut dice, &mut out);
    print!("{out}");
}
