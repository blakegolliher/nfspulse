# Validation record: milestones 0 and 1

What was run to validate these milestones, the exact commands, and what they printed. All of
it can be repeated with `scripts/validate.sh` and `scripts/mutation-check.py`; the full output
of each step is kept in `build/validation/` (not in git).

- Date: 2026-12-31.
- Reference: Rust nfspulse, commit `49cb3c10f100cdcd1e28994115750cf938c869bb` (v0.1.1).
- Blood: `blood 0.0.28 (#de7e0ab5, store vintage #b6a0044a)`. Rust: 1.95.0.
- Machine: Rocky Linux 9.6, kernel 5.14.0, glibc 2.34, x86-64, a VMware guest with 2 CPUs.
- **The machine was not idle.** For the whole day one of the two CPUs was fully used by an
  unrelated long-running process that was not ours to stop. Every timing figure below was
  measured under that load, for both programs alike.

Commands are run from `experimental/blood/` unless a line says otherwise.

## Result in one table

| Step | Command | Result |
| --- | --- | --- |
| Build | `scripts/build.sh` | passed; `build/nfspulse --version` prints `nfspulse 0.1.1` |
| Blood tests | `scripts/test.sh` | 160 of 160 passed, run afresh; 7 property tests on 200 more seeds passed; 160 of 160 passed as an optimized build |
| Reference build | `scripts/build-reference.sh` | passed; `nfspulse 0.1.1` |
| Rust baseline tests | `cargo test --locked --offline --target-dir experimental/blood/build/reference` (from the repository root) | 425 unit tests and 36 end-to-end tests passed, 0 failed |
| Protocol vectors current | `scripts/check-reference-vectors.sh` | `src/reference_vectors_tests.blood is current` |
| Command-line comparison | `scripts/compare-cli.py` | 36 command lines: 33 the same, 3 known differences, 0 failures |
| Probe comparison | `scripts/compare-probe.py --runs 3` | 369 checks, 0 failed (after two checks were replaced; see below) |
| Mutation check | `scripts/mutation-check.py` | 92 planted defects: 92 caught, 0 survived (after two test gaps were closed; see below) |
| Experiments | `blood test` in `experiments/` and `experiments/term/` | 11 of 11 and 1 of 1 passed |

## Blood tests

```
$ scripts/test.sh
ok: check
ok listed=0 picked=160 executed=160 passed=160 failed=0 skipped=0 refused=0     # blood test
ok listed=0 picked=7 executed=7 passed=7 failed=0 skipped=153 refused=0         # blood test --seeds 1000:200
ok listed=0 picked=160 executed=160 passed=160 failed=0 skipped=0 refused=0     # blood test --release
```

The script sets `BLOOD_NO_VERDICT_CACHE=1`, so nothing is answered from the cache
(`executed=160`).

Tests by file: `xdr_tests` 17, `rpc_tests` 39, `reference_vectors_tests` 19 (439 vectors),
`nfs3_tests` 5, `schedule_tests` 9, `flights_tests` 12, `prober_tests` 25, `options_tests`
13, `summary_tests` 11, `headless_tests` 10.

## Rust baseline

```
$ cd ../.. && cargo test --locked --offline --target-dir experimental/blood/build/reference
running 425 tests
test result: ok. 425 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.63s
running 36 tests                                                    # tests/end_to_end.rs
test result: ok. 36 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 11.19s
```

The target directory is this directory's, so the root's `target/` was not written.

## Comparison of the command line

```
$ scripts/compare-cli.py
...
36 command lines: 33 the same, 3 known differences, 0 failures
```

"The same" means standard output, standard error and exit status, byte for byte. Among the
33 are `--help`, `--version`, every out-of-range and malformed value, repeated options, an
unknown option, and a name that does not resolve. The three known differences have the same
exit status and different words; [compatibility.md](compatibility.md) lists them.

## Comparison of the probes

`scripts/compare-probe.py` runs the reference and the Blood build one after the other against
the reference's fake NFS server, in ten server behaviours, and checks what the server saw and
what each program reported. Three runs of all scenarios: 369 checks, 0 failed. The figures
below are from the last run of `scripts/validate.sh`, made on the sources as committed, in
which every step passed; its logs are the ones kept. (An earlier run of the script that day
failed this one step; the next section says why and what was changed.)

What the three runs showed (interval 10 ms; "late" is the program's own count of sends more
than 1 ms behind schedule; figures of the three runs are separated by slashes):

| The server... | Program | Probes | Lost | Late | Middle latency, ms | Middle time between calls at the server, ms |
| --- | --- | --- | --- | --- | --- | --- |
| answers at once | reference | 200 | 0/0/0 | 6/6/2 | 0.125/0.113/0.120 | 10.003/10.006/9.996 |
|  | Blood | 200 | 0/0/0 | 7/11/7 | 0.140/0.132/0.162 | 9.998/10.002/10.004 |
| answers after 5 ms | reference | 200 | 0/0/0 | 2/6/13 | 5.198/5.214/5.325 | 10.000/9.996/9.994 |
|  | Blood | 200 | 0/0/0 | 10/1/6 | 5.216/5.223/5.265 | 10.002/9.999/9.998 |
| answers after 30 ms (three calls in flight) | reference | 100 | 0/0/0 | 6/3/1 | 30.196/30.179/30.261 | 9.997/9.992/9.990 |
|  | Blood | 100 | 0/0/0 | 10/2/2 | 30.261/30.191/30.271 | 9.999/9.995/9.991 |
| answers every second call after 25 ms (replies overtake) | reference | 100 | 0/0/0 | 6/0/5 | 0.314/0.204/0.402 | 10.008/9.998/9.987 |
|  | Blood | 100 | 0/0/0 | 6/4/4 | 1.758/0.304/1.170 | 9.994/9.998/10.000 |
| answers after the timeout | reference | 30 | 30/30/30 | 0/0/1 | n/a | 9.997/9.993/9.994 |
|  | Blood | 30 | 30/30/30 | 3/2/1 | n/a | 10.011/9.960/10.008 |
| answers every second call after the timeout | reference | 100 | 50/50/50 | 2/11/10 | 0.097/0.201/0.184 | 9.998/9.990/10.002 |
|  | Blood | 100 | 50/50/50 | 5/5/2 | 0.115/0.149/0.186 | 9.997/9.994/9.992 |
| answers in fragments | reference | 200 | 0/0/0 | 8/15/10 | 0.151/0.209/0.180 | 9.999/10.002/9.989 |
|  | Blood | 200 | 0/0/0 | 8/7/11 | 0.187/0.210/0.215 | 10.006/10.001/10.002 |
| is silent for 400 ms (timeout 200 ms) | reference | 150 | 20/20/20 | 2/3/8 | 0.107/0.167/0.148 | 9.999/9.998/9.997 |
|  | Blood | 150 | 20/20/20 | 2/9/2 | 0.121/0.215/0.226 | 9.987/9.990/10.007 |
| is not there (closed port) | reference | 3 | 3/3/3 | 0/0/0 | n/a | n/a |
|  | Blood | 3 | 3/3/3 | 0/0/0 | n/a | n/a |
| closes after 5 calls (**expected to differ**) | reference | 50 | 40/40/40 | 0/0/1 | 0.102/0.170/0.232 | reconnects after 250 ms |
|  | Blood | 50 | 45/45/45 | 0/0/0 | 0.322/0.215/0.329 | no reconnect in milestone 1 |

In every scenario the server saw exactly as many NULL calls from the Blood build as from the
reference, all with the AUTH_NONE credential, on one connection (the reference opens further
connections for its handshake probe, which carry no calls).

In the scenario with overtaking replies, half the latencies are quick and half are slow, so
the middle latency is the slowest of the quick ones: a single measurement, which is why it
moves between 0.2 and 1.8 ms. The check there is on the lowest latency and the 90th
percentile.

**Send punctuality.** Over these three runs the reference counted 127 late sends in 3,399
probes and the Blood build counted 127 in 3,399. Three runs earlier the same day gave 94 and
111. Both figures are high for either program and are the machine's doing (see the note at
the top): the time between two calls at the server strayed from the interval, at the 99th
percentile of a run, by 0.5 to 7.6 ms for the reference and by 1.1 to 8.7 ms for the Blood
build. On this evidence the two behave alike under load. It is not evidence that either is
better, and no such claim is made.

### Two checks were replaced after the first attempt

The first run of this comparison failed 8 of 363 checks. All eight were of two kinds, and
both kinds failed for the reference as well as for the Blood build:

- "highest latency of a slow reply is within 0.8 ms of the server's delay" (6 failures, 3
  for each program: the highest of fifty measurements was 27 to 36 ms against a delay of
  25 ms);
- "time from the first call to the last is within 3 ms of (count − 1) × interval" (2
  failures, both the reference's: 983.7 ms and 998.0 ms against 990 ms).

A maximum, and a span between two single sends, each move by milliseconds when one wake-up
is late, and on this machine one often was. So the checks were measuring the machine. They
were replaced by statistics that test the same properties and do not depend on a single
measurement: the 90th percentile of the latencies (which is one of the slow replies, since
half are slow), and the middle time between calls that are half a run apart, with a
tolerance of 1 ms (tighter than before). The reasons are written beside the constants in the
script. The log of the first attempt is kept as
`build/validation/compare-probe-first-attempt.log`.

This is a change to a check after it failed, which the project's rules treat with suspicion,
so it is recorded here in full. The implementer's judgement is that the checks were wrong and
the programs were not: the reference failed them too.

## Mutation check

`scripts/mutation-check.py` plants 92 defects, one at a time, in a scratch copy of the
package, and runs the whole suite on each.

```
$ scripts/mutation-check.py
...
92 caught by a test, 0 refused by the compiler, 0 survived, 0 not planted
```

By file: xdr 6, rpc 29, nfs3 3, schedule 6, flights 7, prober 20, summary 7, headless 10,
options 4.

What the check found on the way, and what was done:

| Finding | What was done |
| --- | --- |
| `rpc`: lowest and highest version of a mismatch could be swapped without a test failing | A test with unequal versions was added to `rpc_tests` |
| `prober`: the wait could ignore the next deadline while probes were still to be sent, without a test failing. Losses were then reported up to one interval late, and after answers that came later | A test of the order in which outcomes become known was added to `prober_tests` |
| `headless`: removing the code that dropped repeated addresses failed no test | The code was removed, not tested: the resolver's documented contract is a list without duplicates, so it was dead code |
| Two property tests (`rpc_tests`, `schedule_tests`) ran for ever under some defects instead of failing | Their loops got fixed bounds. The rule is now in `AGENTS.md` |
| The script itself left test programs running after a timeout | It now stops the whole process tree |

One verdict is weaker than the others. For 91 defects a test fails with an assertion. For
one (`schedule: a slot is due one nanosecond late`) the whole suite does not end within the
script's limit of 120 seconds, and that counts as caught: with that defect the simulated
prober asks for a wait of zero nanoseconds over and over, and on the simulated clock no time
passes. The same defect fails four assertions when `schedule_tests.blood` is run alone. A
test run that hangs is a poor way to learn of a defect; turning this one into a failure needs
a guard against a loop that makes no progress on the simulated clock, which is noted for
milestone 2.

The figure in the table above is from one uninterrupted run over the final sources. Earlier
runs of the same script, in parts, are what produced the findings.

## Experiments (milestone 0)

```
$ cd experiments && blood test
ok listed=0 picked=11 executed=11 passed=11 failed=0 skipped=0 refused=0
$ cd experiments/term && blood test
ok listed=0 picked=1 executed=0 passed=1 failed=0 skipped=0 refused=0 cached=1
```

The programs (`timing`, `tasks`, `tcp`, `signals`, `bind`) were run by hand; their results
are in [feasibility.md](feasibility.md).

## Isolation

- `git status --short` before the commit listed `experimental/` and the owner's untracked
  `start.md`, and nothing else. `start.md` is not part of the commit.
- No file outside `experimental/blood/` is changed by the commit.
- The reference and its tests were built into `experimental/blood/build/reference`; the
  root's `target/` was not written.

## Not run, and why

| What | Why not |
| --- | --- |
| A comparison against a real NFS server | Milestone 1 has no reconnecting, no handshake and no GETATTR, so there is little to compare beyond what the fake server shows; and it needs the owner's word. Planned for milestone 2 |
| Any measurement on an idle machine | None was available; see the note at the top |
| A run under deliberate CPU pressure | The machine already was under pressure; a controlled comparison belongs to milestone 2 and 6 |
| A static (musl) build | No musl sysroot on this machine; see [feasibility.md](feasibility.md) |
| A kernel before 5.11 | None at hand; risk R4 |
| IPv6 targets | Not exercised by any test of this milestone; risk R9 |
| A source port below 1024 | Needs root; the unprivileged case was run (`experiments/bind.blood`) |
| Benchmarks | Milestone 6. No performance claim is made |
