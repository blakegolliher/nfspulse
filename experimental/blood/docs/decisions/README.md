# Decision records

One file for each architectural decision. Each has the same nine headings: the problem, what
the Rust reference does, the alternatives Blood offers, what was selected, why, what it costs,
the evidence, the known limitations, and what would reopen the decision.

A record marked **Proposed** describes a decision that is not yet made: its milestone has not
begun, and the project owner has not approved it.

| No. | Decision | State |
| --- | --- | --- |
| [0001](0001-toolchain.md) | Blood 0.0.28, pinned | Accepted; confirmed by the owner for the beta (0012) |
| [0002](0002-layout-and-isolation.md) | Layout of this directory and isolation from the Rust project | Accepted |
| [0003](0003-buffers-and-views.md) | Protocol code over reused buffers and borrowed views | Accepted |
| [0004](0004-errors.md) | Failures as typed rows, converted where a layer ends | Accepted |
| [0005](0005-effects-and-simulation.md) | The clock, the network and the poller as services; tests on the simulated host | Accepted |
| [0006](0006-timing-and-waiting.md) | Where the clock is read, and how the loop waits | Accepted |
| [0007](0007-flight-ledger.md) | Calls in flight in chunks of seats indexed by XID | Accepted; its bound was corrected in phase A0, the ring became chunks in phase A2, and its peak was corrected in phase A2.1. The planned new connection before the XIDs run out is record 0022 |
| [0008](0008-concurrency-model.md) | One reactor for all endpoints | Selected in phase A1 and built; retained by the owner for phase A2; provisional until it is measured on a controlled host |
| [0009](0009-tcp-user-timeout.md) | `TCP_USER_TIMEOUT` through the foreign-call service | Approach approved by the owner (0012); built in phase A2 |
| [0010](0010-differential-testing.md) | The reference as the oracle: vectors, a fake server, compared programs | Accepted; its timing checks were revised in phase A0 |
| [0011](0011-command-line.md) | The command line with Blood's `cli`, made to print the reference's words | Accepted; its open question is closed (0012) |
| [0012](0012-owner-decisions-for-beta.md) | The project owner's decisions for the road to a beta | Decided by the owner |
| [0013](0013-liveness-watchdog.md) | A watchdog for loops that wait on the simulated clock | Accepted (phase A0); extended to the reactor's turns in phase A1 |
| [0014](0014-resource-policy.md) | What a run may hold in flight, and the run that is refused | Built; the review of phase A2 accepted the budget of 1 GiB and the sixteen spare descriptors as provisional policies of the beta |
| [0015](0015-output-isolation.md) | Each output stream has a writer thread and a bounded queue | Accepted (phase A2); how long the end of a run may take was decided by the owner (phase A2.1) |
| [0016](0016-engine-failure.md) | A failure of the probing loop is told as one, and ends the run | Accepted (phase A2) |
| [0017](0017-handshake-probe.md) | Handshakes are made in the same reactor | Accepted (phase A2); one attempt a turn and a strict time limit since phase A2.1 |
| [0018](0018-continuous-runs.md) | Runs without an end: signals, bounded statistics, how a run stops | Accepted (phase A2) |
| [0019](0019-performance-verdict.md) | A performance run is qualified, failed or pending, and its exit status says which | Accepted (phase A2.1) |
| [0020](0020-export-handle.md) | The file handle is fetched beside the probes, by a state machine of the endpoint | Accepted (phase B1) |
| [0021](0021-source-ports.md) | One search for reserved source ports, shared by all endpoints | Accepted (phase B1) |
| [0022](0022-planned-reconnection.md) | A connection is replaced before its transaction identifiers repeat | Accepted (phase B1) |
| [0023](0023-json-lines.md) | JSON lines are made in parts by the probing thread, and a run whose reader never reads ends | Accepted (phase B3) |

"Accepted" means: chosen by the implementer and open to the independent review. The review
accepted phase A0 for progression, with four follow-up requirements that phase A1 took up
(0012, decision 14), and phase A1 conditionally, with the findings that phase A2 takes up. It accepted the
architecture of phase A2, with the corrections of phase A2.1.
