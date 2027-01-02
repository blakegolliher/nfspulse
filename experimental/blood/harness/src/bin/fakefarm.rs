//! Runs many of the Rust reference's fake NFS servers in one program, one on
//! each of 127.0.0.1, 127.0.0.2 and so on, all at the same port. After
//! 127.0.0.254 comes 127.0.1.1, and so on up to 127.0.3.254.
//!
//! nfspulse takes one port for all its targets, so a run against several
//! endpoints on one machine needs several addresses. Every address in
//! 127.0.0.0/8 is the loopback interface, so nothing has to be set up.
//!
//! The server is `tests/support/fake_nfs_server.rs`, included here unchanged,
//! as in `fakenfs`.
//!
//! ```text
//! fakefarm --port P [--healthy N] [--delayed N --delay-us D] [--silent N]
//!          [--closing N --close-after-calls C] [--refusing N]
//!          [--getattr-delay-us D]
//! ```
//!
//! The servers are numbered in that order: first the healthy ones, which
//! answer at once; then the delayed ones, which answer after `D`
//! microseconds; then the silent ones, which read every call and answer
//! none; then the closing ones, which close each connection after `C`
//! answers; then the refusing ones, which answer NULL at once and do not
//! hand out the file handle of their export (MNT3ERR_ACCES). Server number `n`, counted from zero, listens at
//! 127.0.(n / 254).(n % 254 + 1): the first 254 at 127.0.0.(n+1).
//!
//! Standard output, one JSON object per line:
//!
//! * at once: `{"servers":N,"port":P}`
//! * for the line `calls` on standard input: for each server one object
//!   `{"server":n,"kind":"healthy","connections":K,"at_us":[...],"getattr_at_us":[...],"mnt":M}`
//!   with the arrival time of every NULL call and of every GETATTR call since
//!   the last time, in microseconds since this program started, and how many
//!   MNT calls came, then `{"end":"calls"}`
//!
//! Each server has the export `/export`, and its port serves MOUNT as well:
//! a client finds the handle with `--export /export --mount-port P`. Every
//! server answers GETATTR after `--getattr-delay-us`.
//!
//! The program ends when standard input closes.

use std::io::{BufRead, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::process::ExitCode;
use std::time::{Duration, Instant};

#[allow(dead_code)]
#[path = "../../../../../tests/support/fake_nfs_server.rs"]
mod fake_nfs_server;

use fake_nfs_server::{
    Behavior, FakeNfsServer, MOUNT_PROCEDURE_MNT, MOUNT_PROGRAM, NFS_PROCEDURE_GETATTR,
    NFS_PROCEDURE_NULL, NFS_PROGRAM, Stall,
};

/// Longer than any run: a server that is silent for this long answers
/// nothing.
const SILENCE: Duration = Duration::from_secs(24 * 60 * 60);

/// How many servers share the third number of their addresses: the last
/// number goes from 1 to 254.
const SERVERS_PER_BLOCK: usize = 254;

/// The most servers: four such blocks, 127.0.0.1 to 127.0.3.254.
const MAX_SERVERS: u64 = 4 * 254;

struct Farm {
    port: u16,
    healthy: u64,
    delayed: u64,
    delay: Duration,
    silent: u64,
    closing: u64,
    close_after_calls: u64,
    refusing: u64,
    getattr_delay: Duration,
}

/// MNT3ERR_ACCES (RFC 1813 section 5.1.5).
const MOUNT_ACCESS_DENIED: u32 = 13;

fn main() -> ExitCode {
    let started = Instant::now();
    let farm = match farm_from_arguments() {
        Ok(farm) => farm,
        Err(message) => {
            eprintln!("fakefarm: {message}");
            return ExitCode::from(2);
        }
    };

    let mut kinds: Vec<(&'static str, Behavior)> = Vec::new();
    for _ in 0..farm.healthy {
        kinds.push(("healthy", Behavior::default()));
    }
    for _ in 0..farm.delayed {
        let behavior = Behavior {
            null_delay: farm.delay,
            ..Behavior::default()
        };
        kinds.push(("delayed", behavior));
    }
    for _ in 0..farm.silent {
        let behavior = Behavior {
            stall: Some(Stall {
                begins: started,
                ends: started + SILENCE,
            }),
            ..Behavior::default()
        };
        kinds.push(("silent", behavior));
    }
    for _ in 0..farm.closing {
        let behavior = Behavior {
            close_after_calls: Some(farm.close_after_calls),
            ..Behavior::default()
        };
        kinds.push(("closing", behavior));
    }
    for _ in 0..farm.refusing {
        let behavior = Behavior {
            mount_refusal: Some(MOUNT_ACCESS_DENIED),
            ..Behavior::default()
        };
        kinds.push(("refusing", behavior));
    }
    for (_, behavior) in &mut kinds {
        behavior.getattr_delay = farm.getattr_delay;
    }

    let mut servers = Vec::with_capacity(kinds.len());
    for (number, (kind, behavior)) in kinds.into_iter().enumerate() {
        // `farm_from_arguments` keeps the count within four blocks, so both
        // numbers fit in a byte.
        let block = u8::try_from(number / SERVERS_PER_BLOCK).unwrap_or(u8::MAX);
        let last = u8::try_from(number % SERVERS_PER_BLOCK + 1).unwrap_or(u8::MAX);
        let address = SocketAddr::from((Ipv4Addr::new(127, 0, block, last), farm.port));
        servers.push((kind, FakeNfsServer::start_at(address, behavior)));
    }

    let mut output = std::io::stdout().lock();
    if writeln!(
        output,
        "{{\"servers\":{},\"port\":{}}}",
        servers.len(),
        farm.port
    )
    .is_err()
        || output.flush().is_err()
    {
        return ExitCode::FAILURE;
    }

    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let written = match line.trim() {
            "calls" => write_calls(&mut output, &servers, started),
            "" => Ok(()),
            other => {
                eprintln!("fakefarm: unknown command {other:?}");
                Ok(())
            }
        };
        if written.is_err() || output.flush().is_err() {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

/// Writes, for each server, when each call since the last time arrived.
fn write_calls(
    output: &mut impl Write,
    servers: &[(&'static str, FakeNfsServer)],
    started: Instant,
) -> std::io::Result<()> {
    for (number, (kind, server)) in servers.iter().enumerate() {
        let calls = server.take_received_calls();
        let connections = server.take_accepted_connection_count();
        let times_of = |program: u32, procedure: u32| -> Vec<String> {
            calls
                .iter()
                .filter(|call| (call.program, call.procedure) == (program, procedure))
                .map(|call| {
                    call.received_at
                        .duration_since(started)
                        .as_micros()
                        .to_string()
                })
                .collect()
        };
        writeln!(
            output,
            "{{\"server\":{number},\"kind\":\"{kind}\",\"connections\":{connections},\"at_us\":[{}],\"getattr_at_us\":[{}],\"mnt\":{}}}",
            times_of(NFS_PROGRAM, NFS_PROCEDURE_NULL).join(","),
            times_of(NFS_PROGRAM, NFS_PROCEDURE_GETATTR).join(","),
            times_of(MOUNT_PROGRAM, MOUNT_PROCEDURE_MNT).len()
        )?;
    }
    writeln!(output, "{{\"end\":\"calls\"}}")
}

/// Reads the farm from the command line.
fn farm_from_arguments() -> Result<Farm, String> {
    let mut farm = Farm {
        port: 0,
        healthy: 0,
        delayed: 0,
        delay: Duration::ZERO,
        silent: 0,
        closing: 0,
        close_after_calls: 1,
        refusing: 0,
        getattr_delay: Duration::ZERO,
    };
    let mut arguments = std::env::args().skip(1);
    while let Some(name) = arguments.next() {
        let Some(text) = arguments.next() else {
            return Err(format!("{name} needs a number"));
        };
        let Ok(number) = text.parse::<u64>() else {
            return Err(format!("{name} needs a number, not {text:?}"));
        };
        match name.as_str() {
            "--port" => {
                farm.port = u16::try_from(number)
                    .map_err(|_| format!("--port {number} is no port number"))?;
            }
            "--healthy" => farm.healthy = number,
            "--delayed" => farm.delayed = number,
            "--delay-us" => farm.delay = Duration::from_micros(number),
            "--silent" => farm.silent = number,
            "--closing" => farm.closing = number,
            "--close-after-calls" => farm.close_after_calls = number,
            "--refusing" => farm.refusing = number,
            "--getattr-delay-us" => farm.getattr_delay = Duration::from_micros(number),
            _ => return Err(format!("unknown option {name}")),
        }
    }
    if farm.port == 0 {
        return Err("--port is needed: the servers share one port".to_string());
    }
    let servers = farm
        .healthy
        .saturating_add(farm.delayed)
        .saturating_add(farm.silent)
        .saturating_add(farm.closing)
        .saturating_add(farm.refusing);
    if servers == 0 || servers > MAX_SERVERS {
        return Err(format!(
            "{servers} servers were asked for; give 1 to {MAX_SERVERS}"
        ));
    }
    Ok(farm)
}
