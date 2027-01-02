//! Writes test vectors from the Rust reference's statistics as a Blood test
//! file.
//!
//! The summary of the Blood program is built on a histogram written after
//! the one the reference takes from the `hdrhistogram` crate, and prints its
//! latencies with floating-point steps that follow the reference's. Whether
//! the two really agree is not something to argue: this program runs the
//! reference's own `ProbeStatistics`, `Layers`, `format_milliseconds` and
//! `stagger` on a few hundred inputs and writes down what they answered. The
//! Blood implementation must answer the same, to the nanosecond and the
//! character.
//!
//! ```text
//! statvectors > ../src/statistics_vectors_tests.blood
//! ```
//!
//! The inputs come from fixed seeds, so the output is the same on every run
//! and `scripts/check-reference-vectors.sh` can tell a stale file from a
//! current one.

use std::fmt::Write as _;
use std::time::Duration;

use nfspulse::endpoint::EndpointId;
use nfspulse::output::format_milliseconds;
use nfspulse::sample::{ProbeKind, ProbeOutcome, Sample};
use nfspulse::schedule;
use nfspulse::statistics::{Layers, ProbeMedians, ProbeStatistics};

/// Vectors per Blood test. A test is one function, and small functions keep
/// a failure easy to find.
const VECTORS_PER_TEST: usize = 25;

/// The generator that both sides use for the latencies of a case, so that a
/// case is a few numbers in the file and not thousands. The Blood test file
/// has the same function.
fn step(state: u64) -> u64 {
    state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407)
}

/// The latency that follows from a generator state, in the shape of the
/// case: 0 spreads evenly from `lo` to `hi`, 1 crowds toward `lo` over many
/// powers of two, as real latencies do, and 2 is always `lo`.
fn latency_of(state: u64, shape: u64, lo: u64, hi: u64) -> u64 {
    let drawn = state >> 11;
    let spread = drawn % (hi - lo + 1);
    match shape {
        0 => lo + spread,
        1 => lo + (spread >> ((drawn >> 40) % 16)),
        _ => lo,
    }
}

/// A small generator of repeatable numbers for the cases themselves.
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
}

fn answered(latency: Duration) -> Sample {
    Sample {
        endpoint: EndpointId(0),
        kind: ProbeKind::Null,
        scheduled_at: Duration::ZERO,
        sent_late: false,
        outcome: ProbeOutcome::Answered { latency },
    }
}

fn nanos(duration: Option<Duration>) -> u64 {
    u64::try_from(duration.expect("the case has answers").as_nanos())
        .expect("a latency fits in 64 bits")
}

fn option_text(duration: Option<Duration>) -> String {
    match duration {
        Some(duration) => format!(".Some({})", duration.as_nanos()),
        None => ".None".to_string(),
    }
}

fn percentile_cases(out: &mut String) {
    let mut dice = Dice(0x5eed_0001_cafe_f00d);
    // Timeout, lowest and highest latency, by hand: the corners.
    let mut cases: Vec<(u64, u64, u64, u64, u64, u64)> = vec![
        // seed, count, shape, lo, hi, timeout
        (1, 1, 0, 1, 1, 2_000_000_000),
        (2, 1, 0, 0, 0, 2_000_000_000),
        (3, 2, 0, 5_000_000, 7_000_000, 2_000_000_000),
        (4, 3, 0, 1, 3, 2_000_000_000),
        (5, 100, 0, 2_047, 2_048, 2_000_000_000),
        (6, 100, 0, 2_040, 2_060, 2_000_000_000),
        (7, 1_000, 0, 4_090, 4_100, 2_000_000_000),
        (8, 10_000, 0, 1, 10_000, 2_000_000_000),
        (9, 9_999, 1, 100_000, 50_000_000, 2_000_000_000),
        (10, 10_000, 1, 100_000, 50_000_000, 2_000_000_000),
        (11, 10_001, 1, 100_000, 50_000_000, 2_000_000_000),
        (12, 500, 2, 1_999_999_999, 1_999_999_999, 2_000_000_000),
        (13, 500, 2, 2_000_000_000, 2_000_000_000, 2_000_000_000),
        // Latencies above the timeout cannot occur in a run. The histogram
        // counts them in its last bucket all the same.
        (14, 200, 0, 1_900_000_000, 2_600_000_000, 2_000_000_000),
        (15, 200, 0, 3_000_000_000, 9_000_000_000, 2_000_000_000),
        (16, 50, 0, 1, 5_000_000, 1_000_000),
        (17, 300, 0, 0, 3, 1),
        (18, 300, 0, 0, 3, 2),
        (19, 2_000, 1, 1_000, 59_000_000_000, 60_000_000_000),
        (20, 2_000, 0, 59_000_000_000, 60_000_000_000, 60_000_000_000),
    ];
    let timeouts = [
        1_000_000,
        100_000_000,
        2_000_000_000,
        10_000_000_000,
        60_000_000_000,
    ];
    while cases.len() < 75 {
        let timeout = timeouts[dice.roll(5) as usize];
        let count = match dice.roll(4) {
            0 => 1 + dice.roll(20),
            1 => 1 + dice.roll(2_000),
            2 => 9_990 + dice.roll(20),
            _ => 1 + dice.roll(30_000),
        };
        let lo = match dice.roll(3) {
            0 => dice.roll(3_000),
            1 => dice.roll(1_000_000),
            _ => dice.roll(timeout / 2 + 1),
        };
        let hi = lo + dice.roll(timeout - lo + 1);
        cases.push((dice.next(), count, dice.roll(3), lo, hi, timeout));
    }

    for (number, chunk) in cases.chunks(VECTORS_PER_TEST).enumerate() {
        writeln!(
            out,
            "test \"the reference's percentiles, cases {} to {}\" {{",
            number * VECTORS_PER_TEST,
            number * VECTORS_PER_TEST + chunk.len() - 1
        )
        .unwrap();
        for &(seed, count, shape, lo, hi, timeout) in chunk {
            let mut statistics = ProbeStatistics::new(Duration::from_nanos(timeout));
            let mut state = seed;
            for _ in 0..count {
                state = step(state);
                statistics.record(&answered(Duration::from_nanos(latency_of(
                    state, shape, lo, hi,
                ))));
            }
            writeln!(
                out,
                "    check(Case {{ seed: {seed}, count: {count}, shape: {shape}, lo: {lo}, hi: {hi}, timeout_ns: {timeout}, fastest: {}, p50: {}, p90: {}, p99: {}, p999: {}, slowest: {} }})",
                nanos(statistics.fastest()),
                nanos(statistics.percentile(50.0)),
                nanos(statistics.percentile(90.0)),
                nanos(statistics.percentile(99.0)),
                nanos(statistics.percentile(99.9)),
                nanos(statistics.slowest()),
            )
            .unwrap();
        }
        writeln!(out, "}}\n").unwrap();
    }
}

fn format_cases(out: &mut String) {
    let mut dice = Dice(0x5eed_0002_cafe_f00d);
    let mut values: Vec<u64> = vec![
        0,
        1,
        499,
        500,
        501,
        999,
        1_000,
        1_499,
        1_500,
        1_501,
        2_500,
        3_500,
        4_500,
        130_000,
        45_000,
        999_499,
        999_500,
        999_501,
        1_234_567,
        1_000_000,
        999_999_999,
        1_000_000_000,
        1_000_000_500,
        2_000_000_000,
        59_999_999_500,
        60_000_000_000,
    ];
    // Latencies that end in exactly half a microsecond, where the two
    // programs could round differently, and latencies of every size.
    while values.len() < 150 {
        values.push(dice.roll(60_000_000) * 1_000 + 500);
    }
    while values.len() < 300 {
        let size = [1_000u64, 1_000_000, 1_000_000_000, 60_000_000_001][dice.roll(4) as usize];
        values.push(dice.roll(size));
    }
    for (number, chunk) in values.chunks(VECTORS_PER_TEST).enumerate() {
        writeln!(
            out,
            "test \"the reference's milliseconds, cases {} to {}\" {{",
            number * VECTORS_PER_TEST,
            number * VECTORS_PER_TEST + chunk.len() - 1
        )
        .unwrap();
        for &value in chunk {
            writeln!(
                out,
                "    assert milliseconds(.Some({value})) == \"{}\"",
                format_milliseconds(Some(Duration::from_nanos(value)))
            )
            .unwrap();
        }
        writeln!(out, "}}\n").unwrap();
    }
}

fn layer_cases(out: &mut String) {
    let mut dice = Dice(0x5eed_0003_cafe_f00d);
    let mut medians: Vec<[Option<u64>; 3]> = vec![
        [None, None, None],
        [Some(300_000), None, None],
        [None, Some(700_000), None],
        [None, None, Some(900_000)],
        [Some(300_000), Some(700_000), None],
        [Some(700_000), Some(300_000), None],
        [Some(500_000), Some(500_000), None],
        [Some(0), Some(0), Some(0)],
        [Some(300_000), Some(700_000), Some(900_000)],
        [Some(900_000), Some(700_000), Some(300_000)],
        [Some(300_000), Some(900_000), Some(700_000)],
        [Some(700_000), Some(300_000), Some(900_000)],
        [Some(900_000), None, Some(700_000)],
        [Some(300_000), None, Some(700_000)],
        [None, Some(900_000), Some(700_000)],
    ];
    while medians.len() < 120 {
        medians.push([(); 3].map(|()| {
            if dice.roll(6) == 0 {
                None
            } else {
                Some(dice.roll(5_000_000))
            }
        }));
    }
    writeln!(out, "test \"the reference's layers\" {{").unwrap();
    for [handshake, null, getattr] in medians {
        let layers = Layers::from_medians(ProbeMedians {
            handshake: handshake.map(Duration::from_nanos),
            null: null.map(Duration::from_nanos),
            getattr: getattr.map(Duration::from_nanos),
        });
        writeln!(
            out,
            "    assert nfspulse.layers.layers_of({}, {}, {}) == nfspulse.layers.Layers {{ network: {}, rpc: {}, metadata: {} }}",
            option_text(handshake.map(Duration::from_nanos)),
            option_text(null.map(Duration::from_nanos)),
            option_text(getattr.map(Duration::from_nanos)),
            option_text(layers.network),
            option_text(layers.rpc),
            option_text(layers.metadata),
        )
        .unwrap();
    }
    writeln!(out, "}}\n").unwrap();
}

fn stagger_cases(out: &mut String) {
    let mut dice = Dice(0x5eed_0004_cafe_f00d);
    let mut cases: Vec<(usize, usize, u64)> = vec![
        (0, 1, 100_000_000),
        (0, 4, 100_000_000),
        (3, 4, 100_000_000),
        (255, 256, 100_000_000),
        (0, 1, 1_000_000),
        (99, 100, 1_000_000),
        (6, 7, 1_000_000),
        (999, 1_000, 60_000_000_000),
    ];
    while cases.len() < 60 {
        let count = 1 + dice.roll(300) as usize;
        let position = dice.roll(count as u64) as usize;
        let interval = 1_000_000 * (1 + dice.roll(60_000));
        cases.push((position, count, interval));
    }
    writeln!(out, "test \"the reference's places in the interval\" {{").unwrap();
    for (position, count, interval) in cases {
        let offsets = schedule::stagger(position, count, Duration::from_nanos(interval));
        writeln!(
            out,
            "    assert nfspulse.schedule.stagger({position}, {count}, {interval}) == {}",
            offsets.rpc.as_nanos()
        )
        .unwrap();
        writeln!(
            out,
            "    assert nfspulse.schedule.stagger_handshake({position}, {count}, {interval}) == {}",
            offsets.handshake.as_nanos()
        )
        .unwrap();
    }
    writeln!(out, "}}").unwrap();
}

fn main() {
    let mut out = String::new();
    out.push_str(
        "/// GENERATED by harness/src/bin/statvectors.rs from the Rust reference. Do not edit.\n\
         ///\n\
         /// What the reference's statistics answered for a few hundred inputs: the percentiles of its\n\
         /// histogram, its layers, its latencies as text, and where it puts an endpoint's probes in\n\
         /// the interval. `scripts/check-reference-vectors.sh` fails when this file is not what the\n\
         /// reference writes today.\n\
         namespace nfspulse.summary\n\n\
         /// The generator of a case's latencies. `harness/src/bin/statvectors.rs` has the same one.\n\
         priv fn step(state: u64) -> u64 {\n    \
             state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407)\n\
         }\n\n\
         priv fn latency_of(state: u64, shape: u64, lo: u64, hi: u64) -> u64 {\n    \
             let drawn = state >> 11\n    \
             let spread = drawn % (hi - lo + 1)\n    \
             if shape == 0 { lo + spread } else if shape == 1 { lo + (spread >> ((drawn >> 40) % 16)) } else { lo }\n\
         }\n\n\
         priv struct Case {\n    \
             seed: u64\n    count: u64\n    shape: u64\n    lo: u64\n    hi: u64\n    timeout_ns: u64\n    \
             fastest: u64\n    p50: u64\n    p90: u64\n    p99: u64\n    p999: u64\n    slowest: u64\n\
         }\n\n\
         priv fn check(case: Case) {\n    \
             let tally = Tally.new(case.timeout_ns)\n    \
             let state = case.seed\n    \
             for _ in 0..case.count {\n        \
                 state = step(state)\n        \
                 tally.record(nfspulse.prober.Sample { slot: 0, scheduled_ns: 0, sent_late: false, outcome: .Answered { latency_ns: latency_of(state, case.shape, case.lo, case.hi) } })\n    \
             }\n    \
             assert tally.answered() == case.count\n    \
             assert tally.fastest() == .Some(case.fastest)\n    \
             assert tally.percentile(500) == .Some(case.p50)\n    \
             assert tally.percentile(900) == .Some(case.p90)\n    \
             assert tally.percentile(990) == .Some(case.p99)\n    \
             assert tally.percentile(999) == .Some(case.p999)\n    \
             assert tally.slowest() == .Some(case.slowest)\n\
         }\n\n",
    );
    percentile_cases(&mut out);
    format_cases(&mut out);
    layer_cases(&mut out);
    stagger_cases(&mut out);
    print!("{out}");
}
