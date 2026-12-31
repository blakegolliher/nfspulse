# 0010. The reference as the oracle: vectors, a fake server, compared programs

State: accepted.

## Problem

"The Blood tests pass" says that the Blood code does what the implementer thinks it should.
The brief asks for more: evidence that it does what the reference does, obtained without
changing the reference or its tests, and with tolerances that are stated instead of chosen
after the fact.

## Relevant Rust implementation

The reference has what an oracle needs:

- its RPC functions are public items of its library crate (`nfspulse::rpc`);
- its end-to-end tests use a fake NFS server, `tests/support/fake_nfs_server.rs`, that
  answers NULL, GETATTR, MOUNT and the port mapper, with switches for delays, stalls,
  fragmented replies and closing connections, and that logs every call it receives;
- the program itself prints a summary and JSON that can be compared.

## Blood-native alternatives

1. Write a fake server in Blood. Then both sides of the comparison come from the same hand.
2. Compare only the two programs' outputs against a real NFS server. Realistic, but the
   server's behaviour cannot be chosen, and the reviewer cannot repeat it.
3. Make the reference's own code the oracle, through a small adapter that lives in this
   directory.

## Selected approach

Alternative 3, on three levels. The adapter is the Rust crate in `harness/`, which depends
on the reference by path and builds into its own `target/`.

1. **Protocol vectors.** `harness/src/bin/refvectors.rs` runs the reference's `encode_call`,
   `decode_reply` and `RecordAssembler` on inputs from a fixed seed (100 calls, 250 replies of
   which most are damaged in some way, 89 byte streams cut into reads of random sizes) and
   writes what they answered as a Blood test file, `src/reference_vectors_tests.blood`. The
   Blood code must give the same bytes, the same records and the same error sentences. The
   file is committed, so the Blood tests need no Rust; `scripts/check-reference-vectors.sh`
   regenerates it and fails if it differs.
2. **The fake server as a program.** `harness/src/bin/fakenfs.rs` includes the reference's
   fake server file unchanged (`#[path]`), starts it with a behaviour chosen on the command
   line, prints its port, and on request prints the log of the calls it received.
3. **Compared programs.** `scripts/compare-probe.py` runs the reference and the Blood build,
   one after the other, against a fresh fake server in each of ten behaviours, and checks
   what the server saw (calls, credential, arrival times) and what each program reported.
   `scripts/compare-cli.py` compares the text and exit status of 36 command lines.

Tolerances are constants at the top of `compare-probe.py`, each with its reason:

| What | Tolerance | Why |
| --- | --- | --- |
| Counts (probes, lost, errors, calls at the server) | exact | they do not depend on timing in these scenarios |
| Middle time between calls at the server | 0.5 ms around the interval | several times what either program needs; far below what waiting for replies would add |
| Middle time between calls half a run apart | 1 ms around half the count × the interval | an absolute schedule does not drift; a middle value, because one late send moves a single span by milliseconds |
| Middle latency, one program against the other | 0.3 ms | both on loopback |
| A latency against the server's own delay (lowest, middle, or 90th percentile; never the highest alone) | from the delay to the delay + 0.8 ms | two trips over loopback and two wake-ups; never below the delay |
| Probes lost to a 400 ms stall with a 200 ms timeout | 20 ± 2 | where the run's 10 ms grid falls against the stall |

A scenario where the two are known to differ in milestone 1 (the server closes the
connection; the reference reconnects) is run too, under its own heading, and holds the Blood
build to what its documents say it does.

## Reasoning

The reference's own encoder and its own fake server cannot share a misunderstanding with the
Blood code. The vectors pin the protocol down to the byte without a network; the fake server
gives chosen, repeatable server behaviour; the compared programs catch what unit tests
cannot, such as where the clock is read.

## Tradeoffs

The comparisons need a Rust toolchain and about a minute and a half to build the reference.
The timing comparisons run in real time on loopback and can fail on a busy machine; they are
not part of `blood test` for that reason.

## Evidence

The validation record of milestone 1 has the output of all of it, and the account of two
checks that were first written on single measurements (a maximum, a span between two sends),
failed for the reference as often as for the Blood build on a busy machine, and were replaced
by the statistics in the table above.

## Known limitations

- Loopback is not a network. Nothing here shows behaviour under packet loss, real latency
  or a real NFS server.
- The fake server's log has the time a call was fully read, so arrival times include the
  server's own scheduling.
- The vectors cover the RPC layer only; the layers above it are compared through the
  programs.

## Conditions to revisit

Each milestone adds scenarios (reconnecting, handshakes, GETATTR, JSON lines). When JSON
output exists, the comparison should read the JSON of both programs instead of the summary
text.
