# Compatibility with the reference

The reference is the Rust nfspulse at commit `49cb3c10f100cdcd1e28994115750cf938c869bb`
(v0.1.1). This document lists every feature of it, and what this implementation does with
each today. It is the place where a difference is admitted. A difference that is not listed
here is a defect.

State of each feature:

- **Same**: implemented, and compared with the reference by a test or a script that is named.
- **Differs**: implemented, with a difference that is described.
- **Refused**: the option is parsed as in the reference, and the run then ends with status 1
  and a sentence that names the phase the feature comes with. Nothing is left out silently.
- **A2**, **B1**, **B2**, **B3**, **C**: not implemented; comes with that phase of the plan
  ([milestones.md](milestones.md)).

This is the state at the end of phase A1.

## Command line

Parsing is complete: every option, bound, default and error text of the reference.

| Feature | State | Evidence |
| --- | --- | --- |
| `--help`, `-h`: the whole page, status 0 | Same | `compare-cli.py`; `options_tests` |
| `--version`, `-V`: `nfspulse 0.1.1`, status 0 | Same | `compare-cli.py` |
| `<TARGET>...`: one or more, required | Same | `options_tests`; `headless_tests` |
| `--interval <MS>`: 1 to 1000, default 100 | Same | `compare-cli.py`; `options_tests` |
| `--timeout <MS>`: 1 to 60000, default 2000 | Same | as above |
| `--count <N>`: at least 1 | Same up to 8,000,000 probes in all (the count times the endpoints); above that Refused until B2 | `headless_tests` |
| `--port <PORT>`: 0 to 65535, default 2049 | Same | `compare-cli.py` |
| `--export <PATH>` | Refused (B1) | `headless_tests` |
| `--mount-port <PORT>`: 1 to 65535, requires `--export` | Parsing Same except one wording; then Refused (B1) | below |
| `--reserved-port` | Refused (B1) | `headless_tests` |
| `--json` | Refused (B3) | `headless_tests` |
| A run without `--count` (the terminal UI) | Refused (C) | `headless_tests` |
| More than one target: every target is probed, in the order given | Same | `headless_tests`; `measure-reactor.py` |
| A name with more than one address: one endpoint for each, IPv4 before IPv6, each kind in numeric order, labelled `name (address)` | Same | `headless_tests` |
| An address that two targets name is probed once, under the first | Same | `headless_tests` |
| An IPv6 address in the brackets of a URL | Same | `headless_tests` |
| An IPv6 link-local address with a scope (`fe80::1%eth0`) | **Differs**: not accepted; it is taken for a name and does not resolve | not tested |
| A run whose calls in flight could need more than 1 GiB in the worst case | **Differs**: Refused before it starts, where the reference starts it. Only the shortest intervals with the longest timeouts and more than 85 endpoints | `headless_tests`; `capacity_tests`; [decisions/0014](decisions/0014-resource-policy.md) |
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
| XIDs go on across the connections of one endpoint | Same. Here the XID of a request that could not be written is used up as well, which the reference's also is | `reactor_tests` |
| Each endpoint has its own XIDs | Differs in the start only: the reference reads the clock for each endpoint, this build reads it once and sets the endpoints 2^24 apart. An XID has to be unique on its connection, and is | `headless_tests` |
| NFSv3 NULL with AUTH_NONE | Same on the wire | `compare-probe.py` (program, procedure, credential as the server saw them) |
| NFSv3 GETATTR, with AUTH_SYS | B1 | |
| MOUNT v3 (MNT, UMNT), port mapper v2 (GETPORT) | B1 | |
| Client identity for AUTH_SYS (effective uid and gid, host name) | B1 | |
| Reserved source port | B1 | |
| `TCP_NODELAY` on the RPC connection | Same | `std.sys.Net.connect_finish` sets it |
| `TCP_USER_TIMEOUT` on the RPC connection | A2 | see below |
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
| Connection lost: calls in flight are lost at once | Same | `prober_tests`; `reactor_tests` |
| Reconnect after 250 ms, doubling to 5 s; a reply to a call in flight makes the wait short again | Same | `reactor_tests` (the waits, to the nanosecond); `compare-probe.py` (a server that closes after five calls) |
| An attempt to connect is given up after the probe timeout | Same | `reactor_tests` |
| The slots that came due during an attempt to connect are lost and not late, whatever their age | Same | `reactor_tests` |
| After a write fails, the rest of the batch is judged by the clock reading the batch began with | Same since phase A1; the loop of milestone 1 took a fresh reading, which the review of phase A0 found | `prober_tests` |
| Every endpoint is connected before the run starts | Same in effect. The reference connects them one after another, and a server that does not answer holds up the others for the timeout; this build connects them all at the same time | `reactor_tests`; `headless_tests` |
| The first probe is 50 ms after start-up | Same | `headless_tests` |
| Endpoints staggered within the first half of the interval | Same, to the nanosecond | `schedule_tests` (the reference's figures); `headless_tests` |
| One endpoint's trouble leaves another endpoint's probes alone | Same in what is measured; reached differently (one thread here, two threads an endpoint there) | `reactor_tests`; `measure-reactor.py`; [decisions/0008](decisions/0008-concurrency-model.md) |
| Timetables kept when the machine is short of processors | **Differs in the measurements so far**, which are provisional: at 32,000 probes a second, on two processors shared with the fake servers, this implementation fell behind its timetables in five of six runs and the reference in two. With a processor for the client alone it kept up. No difference was seen at 10,000 probes a second or fewer | `measure-reactor.py`; [validation-a1.md](validation-a1.md), section 4.4; [decisions/0008](decisions/0008-concurrency-model.md) |
| Handshake probe once a second | A2 | |
| GETATTR probe | B1 | |
| Layers (network, rpc, metadata) | A2 and B1, with the probes they are built from | |
| Slowness against peers | C (display only) | |

## Output

| Feature | State |
| --- | --- |
| Summary at the end of a counted run | Differs, see below |
| Summary on Ctrl-C or SIGTERM | A2. Today the program ends at once, without a summary |
| JSON Lines (`--json`) | Refused (B3). The derive writes the reference's line byte for byte in an experiment |
| Terminal UI | Refused (C) |
| Notes on standard error as `<endpoint>: <sentence>`, as they happen | Same but for the operating system's number, see below |
| Exit status 0 for a counted run that completed, even with every probe lost | Same (`compare-probe.py`) |

### The summary

Same: the first line, a table for each endpoint in the order of the endpoints with a blank
line before it, the endpoint's label, the column heading, the layout and rounding of the
`null` row, `n/a` for a figure that does not exist, `n/a` for p99.9 below 10,000 answers, and
the paragraph that explains latencies and late sends.

Different, all of it visible in the text itself:

- A second line says what this is: `Experimental Blood build, phase A1: NULL probes, one
  connection for each endpoint.`
- There is no `handshake` row and no layers, and the closing paragraph says so in place of the
  reference's explanation of layers.
- **Percentiles are exact** (nearest rank over all latencies). The reference reads them from a
  histogram with three significant digits and reports a bucket's upper edge, so its p50, p90,
  p99 can be up to 0.1 % higher than the exact value. Minimum and maximum are exact in both.
  Phase B2 replaces the exact figures with a histogram of documented accuracy
  ([decisions/0012](decisions/0012-owner-decisions-for-beta.md), decision 3).
- Milliseconds are rounded from whole nanoseconds, a half upward. The reference formats a
  floating-point number with `{:.3}`. The two can differ in the last digit only for a latency
  that ends in exactly 500 ns, and then by 0.001 ms.

### Notes on standard error

The sentences are the reference's, word for word: `cannot connect to <address>: <reason>; the
endpoint starts as down` before the run, `...; trying again in <N> ms` and `<reason>;
reconnecting in <N> ms` during it, `connected`, and the reason of a refused call. As in the
reference they are printed as they happen, and a sentence is not repeated while it is the
last one printed for its endpoint.

- The operating system's reason is worded without Rust's suffix: `Connection refused` where
  the reference prints `Connection refused (os error 111)`. The owner has decided that the
  number is not required.
- One sentence has no counterpart in the reference: `<reason>; the endpoint stays down`,
  when the poller itself has failed and no connection can be waited for any more.
- The sentences are written between two turns of the reactor, with a write that waits if
  nobody reads standard error. The reference writes them from its main thread, where a write
  that waits delays no probe. See [risk-register.md](risk-register.md), R15.

## Not in this build, and easy to miss

- **`TCP_USER_TIMEOUT` is not set.** The reference sets it to the probe timeout so that the
  kernel gives up a connection whose peer has vanished. Without it, probes to a vanished peer
  are still lost at their deadlines, one by one, but the connection itself is not declared
  dead, so the endpoint does not reconnect until the kernel's own, much longer, limit. The
  option needs the foreign-call service; see
  [decisions/0009](decisions/0009-tcp-user-timeout.md). Phase A2.
- **No signal handling.** Ctrl-C ends the program without a summary.
- **The latency of every answered probe is kept until the summary**, eight bytes each, which
  is why a run is limited to 8,000,000 probes. The reference keeps histograms.
- **No handshake probe**, so one connection for each endpoint where the reference opens
  another every second.
- **The connection attempt at start-up** is bounded by the probe timeout, as in the reference.
- **The binary is linked dynamically** against glibc. The reference's release is a static musl
  binary. See [feasibility.md](feasibility.md).
