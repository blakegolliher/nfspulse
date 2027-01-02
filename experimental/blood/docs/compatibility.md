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
- **B1**, **B2**, **B3**, **C**: not implemented; comes with that phase of the plan
  ([milestones.md](milestones.md)).

This is the state at the end of phase B3.

## Command line

Parsing is complete: every option, bound, default and error text of the reference.

| Feature | State | Evidence |
| --- | --- | --- |
| `--help`, `-h`: the whole page, status 0 | Same | `compare-cli.py`; `options_tests` |
| `--version`, `-V`: `nfspulse 0.1.1`, status 0 | Same | `compare-cli.py` |
| `<TARGET>...`: one or more, required | Same | `options_tests`; `headless_tests` |
| `--interval <MS>`: 1 to 1000, default 100 | Same | `compare-cli.py`; `options_tests` |
| `--timeout <MS>`: 1 to 60000, default 2000 | Same | as above |
| `--count <N>`: at least 1 | Same, without a limit of its own | `headless_tests` |
| `--port <PORT>`: 0 to 65535, default 2049 | Same | `compare-cli.py` |
| `--export <PATH>`: 1 to 1024 bytes | Same | `compare-cli.py`; `options_tests`; `compare-probe.py` |
| `--mount-port <PORT>`: 1 to 65535, requires `--export` | Same except one wording | `compare-probe.py`; below |
| `--reserved-port` | Same in effect: every RPC connection to MOUNT and NFS leaves from a port between 512 and 1023, never twice in a row from the same one. **Differs** in which: one search for all endpoints ([decisions/0021](decisions/0021-source-ports.md)) | `connection_tests`; `export_tests` |
| An export that a server refuses, or a `--mount-port` on which no endpoint hands out the handle: no probe, a sentence, status 1 | Same | `headless_tests`; `compare-probe.py` |
| `--json`: a line for each second, with every endpoint in it, instead of the summary | Same | `compare-json.py`; `second_log_tests`; `headless_tests` |
| A `--json` run whose reader stops reading | **Differs**: the lines wait, up to 256 MiB or 65,536 lines, and then the run ends with status 1 and a sentence. The reference keeps them until memory runs out ([decisions/0023](decisions/0023-json-lines.md)) | `headless_tests` |
| A `--json` run whose reader has gone (`head`) | Same: the run ends with status 0 | `compare-json.py`; `headless_tests` |
| A run without `--count`, standard output not a terminal: probes until SIGINT, SIGTERM or SIGHUP, then the summary | Same | `headless_tests`; `output-and-signals.py` |
| A reader of standard output that stops reading, after a run that ended by itself | Same: the program waits without a limit and delivers the whole summary when the reader goes on. Its sockets are closed by then | `output-and-signals.py` |
| A signal while the summary is being read | **Differs**: the first SIGINT, SIGTERM or SIGHUP gives the reader five seconds more, the second ends the program at once with 128 and the signal's number. The reference goes on waiting without a limit and takes no signal then. Decided by the owner ([decisions/0015](decisions/0015-output-isolation.md)) | `output-and-signals.py`; `headless_tests` |
| A run that a signal stopped, whose reader does not read | **Differs**: ends within five seconds of the signal, for both streams together, with status 1 and a sentence. The reference waits without a limit | `output-and-signals.py`; `headless_tests` |
| Standard error that nobody reads | **Differs**: never holds up the probes, and the end of the program for at most five seconds; what was left out is counted and said. In the reference the main thread stops in the write until somebody reads | `output-and-signals.py` |
| A run without `--count` on a terminal (the terminal UI) | Refused (C), with the way to run without it | `headless_tests` |
| More than one target: every target is probed, in the order given | Same | `headless_tests`; `measure-reactor.py` |
| A name with more than one address: one endpoint for each, IPv4 before IPv6, each kind in numeric order, labelled `name (address)` | Same | `headless_tests` |
| An address that two targets name is probed once, under the first | Same | `headless_tests` |
| An IPv6 address in the brackets of a URL | Same | `headless_tests` |
| An IPv6 link-local address with a scope (`fe80::1%eth0`) | **Differs**: not accepted; it is taken for a name and does not resolve | not tested |
| A run whose calls in flight could need more than 1 GiB in the worst case | **Differs**: Refused before it starts, where the reference starts it. Only the shortest intervals with the longest timeouts and more than 183 endpoints | `headless_tests`; `capacity_tests`; [decisions/0014](decisions/0014-resource-policy.md) |
| A run that needs more open files than the process may have | Same status 1 and no summary, **different words**: this build works the number out before it opens anything and says what to change (`20 endpoints need 56 open files, ...; raise the limit (ulimit -n 56)`). The reference ends at the first socket it cannot have (`cannot set up a socket to reach 127.0.0.29:32111: Too many open files`) | `headless_tests`; `output-and-signals.py` |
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
| XIDs go on across the connections of one endpoint | Same. The XID of a request that could not be written is used up, and a slot that is never written uses none, in both | `reactor_tests`; `reactor_a2_tests` |
| Each endpoint has its own XIDs | Differs in the start only: the reference reads the clock for each endpoint, this build reads it once and sets the endpoints 2^24 apart. An XID has to be unique on its connection, and is | `headless_tests` |
| NFSv3 NULL with AUTH_NONE | Same on the wire | `compare-probe.py` (program, procedure, credential as the server saw them) |
| NFSv3 GETATTR, with AUTH_SYS | Same, byte for byte | `export_vectors_tests`; `compare-probe.py` |
| MOUNT v3 (MNT, UMNT), port mapper v2 (GETPORT) | Same, byte for byte, and the same error sentences | `export_vectors_tests`; `root_handle_tests` |
| When the handle is fetched | Before the first probe and, for an endpoint that was out of reach, as part of reconnecting: same. **Differs**: all endpoints fetch at the same time, where the reference takes one after another ([decisions/0020](decisions/0020-export-handle.md)) | `export_tests` |
| Client identity for AUTH_SYS (effective uid and gid, host name) | Same | `identity_tests`; `compare-probe.py` |
| A connection that has carried 2^31 calls | **Differs**: it is replaced, without a loss, before an XID repeats ([decisions/0022](decisions/0022-planned-reconnection.md)). The reference goes on | `export_tests` |
| `TCP_NODELAY` on the RPC connection | Same | `std.sys.Net.connect_finish` sets it |
| `TCP_USER_TIMEOUT` on the RPC connection | Same: set to the probe timeout | `sockopt_tests`; `reactor_a2_tests`; `user-timeout-behaviour.py` |
| Nothing is mounted; no procedure that writes is sent | Same: NULL and GETATTR to NFS, GETPORT to the port mapper, MNT and UMNT to MOUNT | `compare-probe.py` checks every call the server received |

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
| A slot of a batch that is further behind than the timeout by the time of its write | **Differs** since phase A2, by the brief of that phase: it is not sent, and is lost and late. The reference judges the whole batch by its first reading and sends it. The two differ only when the client is held up between that reading and the write | `prober_tests` |
| Every endpoint is connected before the run starts | Same in effect. The reference connects them one after another, and a server that does not answer holds up the others for the timeout; this build connects them all at the same time | `reactor_tests`; `headless_tests` |
| The first probe is 50 ms after start-up | Same | `headless_tests` |
| Endpoints staggered within the first half of the interval | Same, to the nanosecond | `schedule_tests` (the reference's figures); `headless_tests` |
| One endpoint's trouble leaves another endpoint's probes alone | Same in what is measured; reached differently (one thread here, two threads an endpoint there) | `reactor_tests`; `measure-reactor.py`; [decisions/0008](decisions/0008-concurrency-model.md) |
| Timetables kept when the machine is short of processors | **Differs in the measurements so far**, which are provisional: at 32,000 probes a second, on two processors shared with the fake servers, this implementation fell behind its timetables in five of six runs and the reference in two. With a processor for the client alone it kept up. No difference was seen at 10,000 probes a second or fewer | `measure-reactor.py`; [validation-a1.md](validation-a1.md), section 4.4; [decisions/0008](decisions/0008-concurrency-model.md) |
| Handshake probe once a second: a new connection, timed, closed; at most 900 ms or the timeout; refused is an error reply | Same. The latency is the time the client needed to establish the connection, as in the reference, and not the round trip on the wire | `reactor_a2_tests`; `handshake_tests`; `measure-reactor.py` (the number the servers saw) |
| A handshake whose end is known only after the time allowed | **Differs**, on purpose: it is lost, however it ended. In the reference a connection or a refusal that the call itself brought counts however long the call took, and one that came while waiting counts if the kernel reported it, also when the thread woke late. The two differ only when the client is held up around the limit ([decisions/0017](decisions/0017-handshake-probe.md)) | `handshake_tests` |
| Overdue handshakes after the client was held up | Same outcomes; **differs in pace**: one attempt for an endpoint in a turn of the loop, where a thread of the reference makes them one after another | `handshake_tests`; `reactor_a2_tests` |
| Handshakes placed in the middle of the endpoint's part of the interval | Same, to the nanosecond | `schedule_tests` |
| Number of handshakes of a counted run | Same | `headless_tests`; `measure-reactor.py` |
| Percentiles from a histogram with three significant digits up to the timeout | Same, to the nanosecond | `statistics_vectors_tests` (from the reference's own histogram) |
| GETATTR probe: a timetable of its own, half an interval behind NULL, on the same connection | Same | `export_tests`; `compare-probe.py` |
| Layers network, rpc and metadata | Same: differences of medians, clamped at zero, `n/a` when a median is missing | `layers_tests`; `statistics_vectors_tests` |
| Slowness against peers: a layer that is above three times the median of its peers, and 0.1 ms above it, for five seconds in a row | Same rule, nothing shows it before phase C | `slowness_tests` |

## Output

| Feature | State |
| --- | --- |
| Summary at the end of a run | Same, see below |
| Summary on SIGINT, SIGTERM or SIGHUP, status 0, also when started with the signal ignored (`nohup`) | Same (`output-and-signals.py`) |
| A signal before the first probe: no summary, the program ends by the signal | Same for a shell, which sees 128 and the signal's number. This build exits with that status where the reference dies of the signal |
| JSON Lines (`--json`): a line once every probe of its second has an outcome, in order; a run that is interrupted ends with the last second that was complete | Same: the lines of both programs differ in nothing but the measured numbers (`compare-json.py`) |
| Terminal UI | Refused (C) |
| Output whose reader does not read | **Differs**: the reference waits for its reader as long as it takes. This build leaves out notes and says how many, and ends five seconds after the run with status 1 if the summary was not taken ([decisions/0015](decisions/0015-output-isolation.md)) |
| A failure of the program's own probing loop | **Differs**: status 3 and a sentence, after the summary of what was measured. The reference has one thread a socket and no such loop ([decisions/0016](decisions/0016-engine-failure.md)) |
| Notes on standard error as `<endpoint>: <sentence>`, as they happen | Same but for the operating system's number, see below |
| Exit status 0 for a counted run that completed, even with every probe lost | Same (`compare-probe.py`) |

### The summary

Same: the first line, a table for each endpoint in the order of the endpoints with a blank
line before it, the endpoint's label, the column heading, the `handshake`, `null` and (with an
export) `getattr` rows with their layout and rounding, `n/a` for a figure that does not exist, `n/a` for p99.9 below 10,000
answers, the line of layers, the percentiles to the last digit, and the paragraph that explains
latencies and late sends.

Two runs with the same figures print the same text: `nfspulse --count 3 --interval 10` at two
addresses where nothing listens gives summaries that `diff` finds identical.

Different:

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
- Three kinds of sentences have no counterpart in the reference: how many notes were left out
  because standard error was not read fast enough, why the probing loop failed, and that the
  summary could not be delivered.
- A writer thread writes them, so a reader that does not read delays no probe. In the
  reference the main thread writes, which delays none either.

## Not in this build, and easy to miss

- **No terminal UI.** Phase C.
- **The binary is linked dynamically** against glibc 2.34 or newer. The reference's release is
  a static musl binary. See [feasibility.md](feasibility.md).
