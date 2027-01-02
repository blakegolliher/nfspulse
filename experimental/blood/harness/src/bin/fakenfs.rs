//! Runs the Rust reference's fake NFS server as a program.
//!
//! The server is the one the reference's own end-to-end tests use,
//! `tests/support/fake_nfs_server.rs`, included here unchanged. A test
//! script starts this program, reads the port from its first line of output,
//! points an nfspulse at that port, and afterwards asks for the log of the
//! calls that arrived.
//!
//! ```text
//! fakenfs [--null-delay-us N] [--slow-null-delay-us N] [--getattr-delay-us N]
//!         [--close-after-calls N] [--fragment-replies]
//!         [--stall-after-ms N --stall-for-ms N]
//!         [--getattr-failure STATUS] [--mount-refusal STATUS]
//! ```
//!
//! The one port serves the MOUNT program as well, so a client that is given
//! `--export /export --mount-port P` with that port finds the file handle.
//! The port mapper is there too, but no client asks for it anywhere but at
//! port 111.
//!
//! Standard output, one JSON object per line:
//!
//! * at once: `{"port":P}`
//! * for the line `calls` on standard input: one object for each call
//!   received since the last time, then `{"end":"calls","count":N}`
//! * for the line `connections`: `{"connections":N}`, the connections
//!   accepted since the last time
//!
//! The program ends when standard input closes.

use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../../../../tests/support/fake_nfs_server.rs"]
mod fake_nfs_server;

use fake_nfs_server::{Behavior, FakeNfsServer, Stall};

fn main() -> ExitCode {
    let started = Instant::now();
    let behavior = match behavior_from_arguments(started) {
        Ok(behavior) => behavior,
        Err(message) => {
            eprintln!("fakenfs: {message}");
            return ExitCode::from(2);
        }
    };
    let server = FakeNfsServer::start(behavior);

    let mut output = std::io::stdout().lock();
    if writeln!(output, "{{\"port\":{}}}", server.address().port()).is_err()
        || output.flush().is_err()
    {
        return ExitCode::FAILURE;
    }

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let written = match line.trim() {
            "calls" => write_calls(&mut output, &server, started),
            "connections" => writeln!(
                output,
                "{{\"connections\":{}}}",
                server.take_accepted_connection_count()
            ),
            "" => Ok(()),
            other => {
                eprintln!("fakenfs: unknown command {other:?}");
                Ok(())
            }
        };
        if written.is_err() || output.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Writes the calls received since the last time, oldest first. The time of
/// each is in microseconds since this program started, so two calls can be
/// compared but none can be compared with a clock outside this process.
fn write_calls(
    output: &mut impl Write,
    server: &FakeNfsServer,
    started: Instant,
) -> std::io::Result<()> {
    let calls = server.take_received_calls();
    for call in &calls {
        let at_us = call.received_at.duration_since(started).as_micros();
        let (uid, gid) = match call.identity {
            Some(identity) => (identity.uid.to_string(), identity.gid.to_string()),
            None => ("null".to_string(), "null".to_string()),
        };
        writeln!(
            output,
            "{{\"at_us\":{at_us},\"program\":{},\"procedure\":{},\"credential_flavor\":{},\"uid\":{uid},\"gid\":{gid},\"connection\":{}}}",
            call.program, call.procedure, call.credential_flavor, call.connection_index
        )?;
    }
    writeln!(output, "{{\"end\":\"calls\",\"count\":{}}}", calls.len())
}

/// Reads the server's behavior from the command line. `started` is the
/// moment the stall window is counted from.
fn behavior_from_arguments(started: Instant) -> Result<Behavior, String> {
    let mut behavior = Behavior::default();
    let mut stall_after = None;
    let mut stall_for = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(name) = arguments.next() {
        if name == "--fragment-replies" {
            behavior.fragment_replies = true;
            continue;
        }
        let Some(text) = arguments.next() else {
            return Err(format!("{name} needs a number"));
        };
        let Ok(number) = text.parse::<u64>() else {
            return Err(format!("{name} needs a number, not {text:?}"));
        };
        match name.as_str() {
            "--null-delay-us" => behavior.null_delay = Duration::from_micros(number),
            "--slow-null-delay-us" => {
                behavior.slow_null_delay = Some(Duration::from_micros(number));
            }
            "--getattr-delay-us" => behavior.getattr_delay = Duration::from_micros(number),
            "--getattr-failure" => behavior.getattr_failure = Some(status(&name, number)?),
            "--mount-refusal" => behavior.mount_refusal = Some(status(&name, number)?),
            "--close-after-calls" => behavior.close_after_calls = Some(number),
            "--stall-after-ms" => stall_after = Some(Duration::from_millis(number)),
            "--stall-for-ms" => stall_for = Some(Duration::from_millis(number)),
            _ => return Err(format!("unknown option {name}")),
        }
    }
    behavior.stall = match (stall_after, stall_for) {
        (Some(after), Some(length)) => Some(Stall {
            begins: started + after,
            ends: started + after + length,
        }),
        (None, None) => None,
        _ => return Err("--stall-after-ms and --stall-for-ms go together".to_string()),
    };
    Ok(behavior)
}

/// A status of MOUNT or NFS, which is a 32-bit number on the wire.
fn status(name: &str, number: u64) -> Result<u32, String> {
    u32::try_from(number).map_err(|_| format!("{name} {number} is no status"))
}
