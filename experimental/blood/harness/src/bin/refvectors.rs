//! Writes test vectors from the Rust reference's RPC code as a Blood test
//! file.
//!
//! The Blood tests beside the sources are written from the RFCs. This program
//! adds a second, independent check: it runs the reference's own
//! `encode_call`, `decode_reply` and `RecordAssembler` on a few hundred
//! inputs and writes down what they answered. The Blood implementation must
//! answer the same, byte for byte and word for word.
//!
//! ```text
//! refvectors > ../src/reference_vectors_tests.blood
//! ```
//!
//! The inputs come from a fixed seed, so the output is the same on every run
//! and `scripts/check-reference-vectors.sh` can tell a stale file from a
//! current one.

use std::fmt::Write as _;

use nfspulse::rpc::{
    AuthSys, Credential, Procedure, RecordAssembler, Xid, decode_reply, encode_call,
};

/// Vectors per Blood test. A test is one function, and small functions keep
/// a failure easy to find.
const VECTORS_PER_TEST: usize = 25;

const CALL_VECTORS: usize = 100;
const REPLY_VECTORS: usize = 250;
const STREAM_VECTORS: usize = 100;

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
            '\n' => out.push_str("\\n"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

/// What the reference makes of a record, as one line of text. The Blood
/// test renders its own result the same way.
fn rendering(record: &[u8]) -> String {
    match decode_reply(record) {
        Ok(reply) => match reply.result {
            Ok(results) => format!("xid {} executed {}", reply.xid, hex(results)),
            Err(rejection) => format!(
                "xid {} refused: {} [reserved port may help: {}]",
                reply.xid,
                rejection,
                rejection.may_need_reserved_port()
            ),
        },
        Err(error) => format!("error: {error}"),
    }
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

/// A reply of one of the shapes of RFC 5531 section 9, before it is damaged.
fn well_formed_reply(dice: &mut Dice) -> Vec<u8> {
    let xid = dice.next() as u32;
    match dice.roll(9) {
        // Success, with an empty verifier and 0 to 3 words of results.
        0 | 1 => {
            let mut reply = words(&[xid, 1, 0, 0, 0, 0]);
            for _ in 0..dice.roll(4) {
                reply.extend(dice.word().to_be_bytes());
            }
            reply
        }
        // Success, with a verifier of 1 to 12 bytes.
        2 => {
            let length = 1 + dice.roll(12) as usize;
            let mut reply = words(&[xid, 1, 0, dice.roll(3) as u32, length as u32]);
            reply.extend(std::iter::repeat_n(0xab, length));
            reply.extend(std::iter::repeat_n(0, (4 - length % 4) % 4));
            reply.extend(words(&[0, dice.word()]));
            reply
        }
        // PROG_UNAVAIL, PROC_UNAVAIL, GARBAGE_ARGS, SYSTEM_ERR.
        3 => words(&[xid, 1, 0, 0, 0, [1, 3, 4, 5][dice.roll(4) as usize]]),
        // PROG_MISMATCH.
        4 => words(&[xid, 1, 0, 0, 0, 2, dice.roll(5) as u32, dice.roll(5) as u32]),
        // RPC_MISMATCH.
        5 => words(&[xid, 1, 1, 0, dice.roll(5) as u32, dice.roll(5) as u32]),
        // AUTH_ERROR with each auth_stat, defined or not.
        6 | 7 => words(&[xid, 1, 1, 1, dice.roll(8) as u32]),
        // Words of any kind.
        _ => {
            let count = dice.roll(10) as usize;
            (0..count).flat_map(|_| dice.word().to_be_bytes()).collect()
        }
    }
}

/// Damages a reply in one of the ways a broken server or network might.
fn damage(dice: &mut Dice, mut reply: Vec<u8>) -> Vec<u8> {
    match dice.roll(8) {
        // Left as it is.
        0..=2 => {}
        // Cut short.
        3 => {
            let keep = dice.roll(reply.len() as u64 + 1) as usize;
            reply.truncate(keep);
        }
        // One word replaced.
        4 | 5 => {
            if reply.len() >= 4 {
                let at = 4 * dice.roll((reply.len() / 4) as u64) as usize;
                reply[at..at + 4].copy_from_slice(&dice.word().to_be_bytes());
            }
        }
        // Bytes added at the end.
        6 => {
            for _ in 0..(1 + dice.roll(6)) {
                reply.push(dice.next() as u8);
            }
        }
        // One byte replaced.
        _ => {
            if !reply.is_empty() {
                let at = dice.roll(reply.len() as u64) as usize;
                reply[at] = dice.next() as u8;
            }
        }
    }
    reply
}

fn call_vectors(dice: &mut Dice, out: &mut String) {
    let mut lines = Vec::new();
    for _ in 0..CALL_VECTORS {
        let xid = dice.next() as u32;
        let procedure = Procedure {
            program: [100_000, 100_003, 100_005, dice.next() as u32][dice.roll(4) as usize],
            version: dice.roll(5) as u32,
            number: dice.roll(22) as u32,
        };
        let argument_words = dice.roll(6) as usize;
        let arguments: Vec<u8> = (0..argument_words)
            .flat_map(|_| dice.word().to_be_bytes())
            .collect();
        let (credential, credential_text) = if dice.roll(3) == 0 {
            (Credential::None, "none()".to_string())
        } else {
            let stamp = dice.next() as u32;
            // Every length around a multiple of four, and the longest name.
            let length = match dice.roll(6) {
                0 => 255,
                1 => 0,
                _ => dice.roll(70) as usize,
            };
            let name: String = (0..length)
                .map(|index| char::from(b'a' + ((index as u64 + dice.roll(3)) % 26) as u8))
                .collect();
            let uid = dice.word();
            let gid = dice.word();
            let auth = AuthSys::try_new(stamp, name.clone(), uid, gid)
                .expect("the name is within the limit");
            (
                Credential::Sys(auth),
                format!("sys({stamp:#010x}, {}, {uid}, {gid})", literal(&name)),
            )
        };
        let record = encode_call(Xid(xid), procedure, &credential, &arguments);
        lines.push(format!(
            "    call({xid:#010x}, {}, {}, {}, {credential_text}, \"{}\", \"{}\")",
            procedure.program,
            procedure.version,
            procedure.number,
            hex(&arguments),
            hex(&record)
        ));
    }
    tests(out, "a call is the reference's record", &lines);
}

fn reply_vectors(dice: &mut Dice, out: &mut String) {
    let mut lines = Vec::new();
    for _ in 0..REPLY_VECTORS {
        let reply = well_formed_reply(dice);
        let record = damage(dice, reply);
        lines.push(format!(
            "    reply(\"{}\", {})",
            hex(&record),
            literal(&rendering(&record))
        ));
    }
    tests(out, "a reply is read as the reference reads it", &lines);
}

fn stream_vectors(dice: &mut Dice, out: &mut String) {
    let mut lines = Vec::new();
    for _ in 0..STREAM_VECTORS {
        // A stream of fragments, some of them not the last of their record,
        // and now and then a mark that claims too much.
        let mut stream = Vec::new();
        for _ in 0..(1 + dice.roll(6)) {
            let length = match dice.roll(12) {
                0 => 0,
                1 => 65_536 + dice.roll(3) as usize,
                _ => dice.roll(24) as usize,
            };
            let last = dice.roll(3) != 0;
            let mark = (if last { 0x8000_0000 } else { 0 }) | length as u32;
            stream.extend(mark.to_be_bytes());
            // An oversized fragment is refused from its mark, so its data is
            // left out to keep this file small.
            if length <= 65_536 && length < 200 {
                stream.extend((0..length).map(|_| dice.next() as u8));
            } else if length == 65_536 {
                stream.extend(std::iter::repeat_n(0x5a, length));
            }
        }
        if dice.roll(4) == 0 {
            let keep = dice.roll(stream.len() as u64 + 1) as usize;
            stream.truncate(keep);
        }
        // Fragments of the full size make a vector of 130 KiB of hex. A few
        // are enough.
        if stream.len() > 4_000 && dice.roll(8) != 0 {
            continue;
        }

        // The stream arrives in reads of these sizes.
        let mut sizes = Vec::new();
        let mut covered = 0;
        while covered < stream.len() {
            let size = 1 + dice.roll((stream.len() - covered).min(40) as u64) as usize;
            sizes.push(size);
            covered += size;
        }

        let mut assembler = RecordAssembler::new();
        let mut seen = Vec::new();
        let mut at = 0;
        'reads: for size in &sizes {
            assembler.extend(&stream[at..at + size]);
            at += size;
            loop {
                match assembler.next_record() {
                    Ok(Some(record)) => seen.push(format!("record {}", hex(&record))),
                    Ok(None) => break,
                    Err(error) => {
                        seen.push(format!("error: {error}"));
                        break 'reads;
                    }
                }
            }
        }
        let sizes_text: Vec<String> = sizes.iter().map(ToString::to_string).collect();
        lines.push(format!(
            "    stream(\"{}\", [{}], {})",
            hex(&stream),
            sizes_text.join(", "),
            literal(&seen.join("; "))
        ));
    }
    tests(out, "a stream is cut into the reference's records", &lines);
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

const HEADER: &str = r#"/// Test vectors from the Rust reference's own RPC code.
///
/// GENERATED: do not edit. `harness/src/bin/refvectors.rs` writes this file by running the
/// reference's `encode_call`, `decode_reply` and `RecordAssembler` on inputs from a fixed seed.
/// `scripts/check-reference-vectors.sh` writes it again and fails if it differs.
///
/// The tests in `rpc_tests.blood` are written from the RFCs. These add what the reference does
/// with a few hundred inputs, many of them damaged, and hold this implementation to the same
/// bytes and the same words.
namespace nfspulse.rpc

priv fn none() -> Credential {
    Credential.None
}

priv fn sys(stamp: u32, machine_name: str, uid: u32, gid: u32) -> Credential needs { std.test.Asserts } {
    match try AuthSys.new(stamp, machine_name, uid, gid) {
        .Ok(auth) => Credential.Sys { auth },
        .Err(_) => {
            std.test.fail_msg("the reference accepted this machine name")
            Credential.None
        },
    }
}

/// The call must encode to `record`, both given in hexadecimal.
priv fn call(xid: u32, program: u32, version: u32, number: u32, credential: Credential, arguments: str, record: str) needs { std.test.Asserts } {
    let out = std.bytes.Bytes.new()
    encode_call(mut out, Xid { raw: xid }, Procedure { program, version, number }, credential, std.enc.hex_decode_vec(arguments) ?? [])
    assert std.enc.hex_str(out.view_of()) == record
}

/// What this implementation makes of a record, as one line of text in the form the generator
/// uses for the reference's result.
priv fn rendering(record: [u8]) -> str {
    try {
        let decoded = decode_reply(record)?
        match decoded.verdict {
            .Executed { results } => "xid ${decoded.xid.text()} executed ${std.enc.hex_str(results)}",
            .Refused { why } => "xid ${decoded.xid.text()} refused: ${why.message()} [reserved port may help: ${why.may_need_reserved_port()}]",
        }
    } catch {
        e => "error: ${e.message()}",
    }
}

/// The record, given in hexadecimal, must be read as `expected` says.
priv fn reply(record: str, expected: str) needs { std.test.Asserts } {
    assert rendering(std.enc.hex_decode_vec(record) ?? []) == expected
}

/// The stream, given in hexadecimal and arriving in reads of `sizes` bytes, must give the
/// records and the error that `expected` lists.
priv fn stream(bytes: str, sizes: [u64], expected: str) needs { std.test.Asserts } {
    let all: Vec<u8> = std.enc.hex_decode_vec(bytes) ?? []
    let assembler = Assembler.new()
    let seen: Vec<str> = []
    let at = 0u64
    let failed = false
    for size in sizes {
        if failed { break }
        assembler.extend(all[at..at + size])
        at += size
        loop {
            let next: Result<Option<Vec<u8>>, RecordTooLarge> = try {
                match assembler.next()? {
                    .Some(record) => Option.Some(record.to_vec()),
                    .None => Option.None,
                }
            }
            match next {
                .Ok(.Some(record)) => {
                    seen.push("record ${std.enc.hex_str(record)}")
                    continue
                },
                .Ok(.None) => break,
                .Err(e) => {
                    seen.push("error: ${e.message()}")
                    failed = true
                    break
                },
            }
        }
    }
    assert std.text.join(seen, "; ") == expected
}

test "a machine name beyond the limit is refused in the reference's words" {
    let refused = try { let _ = AuthSys.new(0, "x".repeat(256), 0, 0)?; "accepted" } catch { e => e.message() }
    assert refused == MACHINE_NAME_REFUSAL
}
"#;

fn main() {
    let mut dice = Dice(0x6e66_7370_756c_7365);
    let mut out = String::from(HEADER);

    let refusal = AuthSys::try_new(0, "x".repeat(256), 0, 0)
        .expect_err("256 bytes are beyond the limit")
        .to_string();
    writeln!(out, "\npriv const MACHINE_NAME_REFUSAL: str = {}", literal(&refusal)).expect("string");

    call_vectors(&mut dice, &mut out);
    reply_vectors(&mut dice, &mut out);
    stream_vectors(&mut dice, &mut out);
    print!("{out}");
}
