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
| [0007](0007-flight-ledger.md) | Calls in flight in a ring indexed by XID | Accepted; its bound was corrected in phase A0 |
| [0008](0008-concurrency-model.md) | One reactor for all endpoints | Selected in phase A1 and built; provisional: at 32,000 probes a second it fell behind on a machine it shared with the servers, and it has yet to be measured on a controlled host |
| [0009](0009-tcp-user-timeout.md) | `TCP_USER_TIMEOUT` through the foreign-call service | Approach approved by the owner (0012); phase A2 implements it |
| [0010](0010-differential-testing.md) | The reference as the oracle: vectors, a fake server, compared programs | Accepted; its timing checks were revised in phase A0 |
| [0011](0011-command-line.md) | The command line with Blood's `cli`, made to print the reference's words | Accepted; its open question is closed (0012) |
| [0012](0012-owner-decisions-for-beta.md) | The project owner's decisions for the road to a beta | Decided by the owner |
| [0013](0013-liveness-watchdog.md) | A watchdog for loops that wait on the simulated clock | Accepted (phase A0); extended to the reactor's turns in phase A1 |
| [0014](0014-resource-policy.md) | What a run may hold in flight, and the run that is refused | Proposed to the owner (phase A1): the budget and the refusal are the owner's to confirm |

"Accepted" means: chosen by the implementer and open to the independent review. The review
accepted phase A0 for progression, with four follow-up requirements that phase A1 takes up
(0012, decision 14).
