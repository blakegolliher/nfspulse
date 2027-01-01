# Compatibility with the reference

The reference is the Rust nfspulse at commit `49cb3c10f100cdcd1e28994115750cf938c869bb`
(v0.1.1). This document lists every feature of it, and what this implementation does with
each today. It is the place where a difference is admitted. A difference that is not listed
here is a defect.

State of each feature:

- **Same**: implemented, and compared with the reference by a test or a script that is named.
- **Differs**: implemented, with a difference that is described.
- **Refused**: the option is parsed as in the reference, and the run then ends with status 1
  and a sentence that names the milestone the feature comes with. Nothing is left out
  silently.
- **M2** to **M7**: not implemented; comes with that milestone of the first plan. The plan
  since then has phases in their place ([milestones.md](milestones.md)): M2 is phases A1 and
  A2, M3 is B1, M4 is B2 and B3, M5 is C, M6 and M7 are D.

## Command line

Parsing is complete: every option, bound, default and error text of the reference.

| Feature | State | Evidence |
| --- | --- | --- |
| `--help`, `-h`: the whole page, status 0 | Same | `compare-cli.py`; `options_tests` |
| `--version`, `-V`: `nfspulse 0.1.1`, status 0 | Same | `compare-cli.py` |
| `<TARGET>...`: one or more, required | Same (parsing) | `options_tests` |
| `--interval <MS>`: 1 to 1000, default 100 | Same | `compare-cli.py`; `options_tests` |
| `--timeout <MS>`: 1 to 60000, default 2000 | Same | as above |
| `--count <N>`: at least 1 | Same up to 1,000,000; above that Refused until M4 | `headless_tests` |
| `--port <PORT>`: 0 to 65535, default 2049 | Same | `compare-cli.py` |
| `--export <PATH>` | Refused (M3) | `headless_tests` |
| `--mount-port <PORT>`: 1 to 65535, requires `--export` | Parsing Same except one wording; then Refused (M3) | below |
| `--reserved-port` | Refused (M3) | `headless_tests` |
| `--json` | Refused (M4) | `headless_tests` |
| A run without `--count` (the terminal UI) | Refused (M5) | `headless_tests` |
| More than one target | Refused (M2) | `headless_tests` |
| A name with more than one address | Refused (M2); the reference probes each address | `headless_tests` |
| Usage errors end with status 2, on standard error | Same | `compare-cli.py` |
| An option given twice is an error | Same | `compare-cli.py` |
| A target that does not resolve: `nfspulse: cannot resolve '...': ...`, status 1 | Same | `compare-cli.py` |
| Other failures: `nfspulse: <sentence>`, status 1 | Same form | `main.blood` |

Three command lines get different words, with the same exit status 2. They come from how
Blood's `cli` library reads a command line, and `compare-cli.py` lists them as known:

| Command line | Reference | Here |
| --- | --- | --- |
| `--port -1 x` | `unexpected argument '-1' found`: `-1` is taken for an option | `invalid value '-1' for '--port <PORT>': -1 is not in 0..=65535`: `-1` is taken for the value |
| `--mount-port 5 y` | `the following required arguments were not provided: --export <PATH>`, with a usage line that repeats what was typed | `the argument '--mount-port <PORT>' requires '--export <PATH>'` |
| `--count 3` (no target) | usage line `nfspulse --count <N> <TARGET>...` | usage line `nfspulse <TARGET>...` |

The project owner has decided that these three stay: small differences in the wording of
errors are acceptable when the meaning, the validation and the exit status are the same
([decisions/0012](decisions/0012-owner-decisions-for-beta.md)).

## Protocol

| Feature | State | Evidence |
| --- | --- | --- |
| XDR: integers, opaque data with padding, limits on lengths | Same | `xdr_tests`; `reference_vectors_tests` |
| ONC RPC v2 call: header, AUTH_NONE, AUTH_SYS credential, empty verifier | Same, byte for byte | 100 calls in `reference_vectors_tests` |
| RPC reply: accepted, each accept status, each rejection, verifier up to 400 bytes, trailing bytes refused | Same, and the same error sentences | 250 replies in `reference_vectors_tests` |
| Record marking: fragments, reassembly, the 64 KiB limit | Same | 89 streams in `reference_vectors_tests` |
| XIDs: sequential from a start that differs between runs | Same: the start is derived from the wall clock and the process identifier | `rpc_tests` |
| NFSv3 NULL with AUTH_NONE | Same on the wire | `compare-probe.py` (program, procedure, credential as the server saw them) |
| NFSv3 GETATTR, with AUTH_SYS | M3 | |
| MOUNT v3 (MNT, UMNT), port mapper v2 (GETPORT) | M3 | |
| Client identity for AUTH_SYS (effective uid and gid, host name) | M3 | |
| Reserved source port | M3 | |
| `TCP_NODELAY` on the RPC connection | Same | `std.sys.Net.connect` sets it |
| `TCP_USER_TIMEOUT` on the RPC connection | M2 | see below |
| Nothing is mounted; no procedure that writes is sent | Same: this build sends NULL only | `compare-probe.py` checks every call the server received |

## Measurement

| Rule | State | Evidence |
| --- | --- | --- |
| A probe is due at start + n × interval; the schedule never waits for a reply | Same | `schedule_tests`; `compare-probe.py` (time between calls, drift over half a run, and the share of calls on their slot, as the server saw them) |
| Calls overlap when the server is slower than the interval | Same | `prober_tests`; `compare-probe.py` (30 ms replies at a 10 ms interval) |
| Latency from just before the write to just after the read, monotonic clock | Same | `prober_tests` (exact, simulated, with a write and a read that take time); `compare-probe.py` (within 0.3 ms of the reference) |
| One clock reading, taken after the read, ends the latency of every reply that the read completed | Same | `prober_tests` (the order of replies within a read changes no latency) |
| Replies matched by XID; out of order; several in one read; one split over reads | Same | `prober_tests`; `compare-probe.py` |
| Lost at send time + timeout; a later reply changes nothing, whether it is an answer or a refusal | Same | `prober_tests` |
| A reply read at the nanosecond of its deadline counts if it is read before the deadline is looked at, and not otherwise | Same, with the same race | `prober_tests` (both outcomes) |
| A reply that arrived in time and is read after its deadline is a loss | Same | `prober_tests` |
| A loss has no latency (`n/a`), never zero | Same | `summary_tests`; `compare-probe.py` |
| Late send above 1 ms behind schedule; not sent when further behind than the timeout (lost and late) | Same | `prober_tests` |
| Without a connection a probe is lost and not late, unless the client is further behind than the timeout (lost and late) | Same since phase A0; milestone 1 never counted such a probe as late | `prober_tests` |
| A call that the socket takes only in part, or not at all, ends the connection; the probe is lost | Same | `prober_tests`; `experiments/sendfull.blood` (a real socket) |
| Unknown or repeated XID ignored | Same | `prober_tests` |
| A refused call is an error reply, not an answer | Same | `prober_tests` |
| Connection lost: calls in flight are lost at once | Same | `prober_tests` |
| Reconnect after 250 ms, doubling to 5 s | M2. Today: no reconnect; every later probe is lost when it is due, and standard error says so | `compare-probe.py`, "expected to differ" |
| The first probe is 50 ms after start-up | Same | `headless_tests` |
| Endpoints staggered within the interval | M2 (one endpoint has offset 0 in the reference too) | |
| Handshake probe once a second | M2 | |
| GETATTR probe | M3 | |
| Layers (network, rpc, metadata) | M4 | |
| Slowness against peers | M5 (display only) | |

## Output

| Feature | State |
| --- | --- |
| Summary at the end of a counted run | Differs, see below |
| Summary on Ctrl-C or SIGTERM | M4. Today the program ends at once, without a summary |
| JSON Lines (`--json`) | Refused (M4). The derive writes the reference's line byte for byte in an experiment |
| Terminal UI | Refused (M5) |
| Notes on standard error as `<endpoint>: <sentence>` | Differs, see below |
| Exit status 0 for a counted run that completed, even with every probe lost | Same (`compare-probe.py`) |

### The summary

Same: the first line, the endpoint's label, the column heading, the layout and rounding of the
`null` row, `n/a` for a figure that does not exist, `n/a` for p99.9 below 10,000 answers, and
the paragraph that explains latencies and late sends.

Different, all of it visible in the text itself:

- A second line says what this is: `Experimental Blood build, milestone 1 of 7: NULL probes on
  one connection.`
- There is no `handshake` row and no layers, and the closing paragraph says so in place of the
  reference's explanation of layers.
- **Percentiles are exact** (nearest rank over all latencies). The reference reads them from a
  histogram with three significant digits and reports a bucket's upper edge, so its p50, p90,
  p99 can be up to 0.1 % higher than the exact value. Minimum and maximum are exact in both.
  Milestone 4 decides whether to reproduce the histogram.
- Milliseconds are rounded from whole nanoseconds, a half upward. The reference formats a
  floating-point number with `{:.3}`. The two can differ in the last digit only for a latency
  that ends in exactly 500 ns, and then by 0.001 ms.

### Notes on standard error

- The sentence for a failed connection ends differently, because this build does not retry:
  `...; this build does not try again, so every probe is lost` where the reference says
  `...; the endpoint starts as down` and then `...; trying again in 250 ms`.
- The operating system's reason is worded without Rust's suffix: `Connection refused` where
  the reference prints `Connection refused (os error 111)`.
- A lost connection and refusals by the server (error replies) are reported when the run is
  over, a refusal with one line for each change of reason. The reference reports each as it
  happens.

## Not in this build, and easy to miss

- **`TCP_USER_TIMEOUT` is not set.** The reference sets it to the probe timeout so that the
  kernel gives up a connection whose peer has vanished. Without it, probes to a vanished peer
  are still lost at their deadlines, one by one, but the connection itself is not declared
  dead. That only matters once there is reconnecting (M2). The option needs the foreign-call service;
  see [decisions/0009](decisions/0009-tcp-user-timeout.md).
- **No signal handling.** Ctrl-C ends the program without a summary.
- **Every sample is kept until the summary**, which is why `--count` is limited. The reference
  keeps histograms.
- **The connection attempt at start-up** is bounded by the probe timeout, as in the reference.
- **The binary is linked dynamically** against glibc. The reference's release is a static musl
  binary. See [feasibility.md](feasibility.md).
