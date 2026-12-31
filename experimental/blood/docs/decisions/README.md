# Decision records

One file for each architectural decision. Each has the same nine headings: the problem, what
the Rust reference does, the alternatives Blood offers, what was selected, why, what it costs,
the evidence, the known limitations, and what would reopen the decision.

A record marked **Proposed** describes a decision that is not yet made: its milestone has not
begun, and the project owner has not approved it.

| No. | Decision | State |
| --- | --- | --- |
| [0001](0001-toolchain.md) | Blood 0.0.28, pinned | Accepted for milestones 0 and 1 |
| [0002](0002-layout-and-isolation.md) | Layout of this directory and isolation from the Rust project | Accepted |
| [0003](0003-buffers-and-views.md) | Protocol code over reused buffers and borrowed views | Accepted |
| [0004](0004-errors.md) | Failures as typed rows, converted where a layer ends | Accepted |
| [0005](0005-effects-and-simulation.md) | The clock, the network and the poller as services; tests on the simulated host | Accepted |
| [0006](0006-timing-and-waiting.md) | Where the clock is read, and how the loop waits | Accepted |
| [0007](0007-flight-ledger.md) | Calls in flight in a ring indexed by XID | Accepted |
| [0008](0008-concurrency-model.md) | One reactor for all endpoints | Proposed for milestone 2 |
| [0009](0009-tcp-user-timeout.md) | `TCP_USER_TIMEOUT` through the foreign-call service | Proposed for milestone 2 |
| [0010](0010-differential-testing.md) | The reference as the oracle: vectors, a fake server, compared programs | Accepted |
| [0011](0011-command-line.md) | The command line with Blood's `cli`, made to print the reference's words | Accepted, one question open |

"Accepted" means: chosen by the implementer for the milestones done so far, and open to the
independent review that follows them.
