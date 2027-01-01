# Feasibility experiments

Disposable programs and tests. Each answers one question about Blood 0.0.28, or about what
Linux does through it, that the design of the product depended on. Most are from milestone
0; `sendfull.blood` is from phase A0. Nothing here is part of the product, and nothing in the product
depends on anything here. What they showed is written up in
[../docs/feasibility.md](../docs/feasibility.md).

This directory is a package of its own (`nfspulse-experiments`), and `term/` is another, so
that what an experiment needs (the foreign-call service, the terminal package) stays out of
the product's manifest.

All commands run from this directory, with `blood` on the path
(`export PATH="$HOME/.blood/bin:$PATH"`).

| File | Question | How to run |
| --- | --- | --- |
| `timing.blood` | How late does a thread wake when it waits for a fixed moment: with the poller, with a sleep, by spinning? | `blood run exp.timing.main` |
| `tcp.blood` | Can a program connect, send and receive raw bytes, wait on the socket until a deadline, and have several calls outstanding? Can `TCP_USER_TIMEOUT` be set? | `blood run exp.tcp.main -- PORT [COUNT [INTERVAL_US [TIMEOUT_US]]]` against `../harness/target/release/fakenfs` |
| `sim_tests.blood` | Can the clock, the network and the poller be swapped for simulated ones, so that a latency is exact and a timeout takes no real time? | `blood test sim_tests.blood` |
| `tasks.blood` | What does handing a message from one task to another cost, and how late does a sleeping task wake? | `blood run exp.tasks.main` |
| `tasks_tests.blood` | Do scopes join their tasks, and does cancelling wake a task that is blocked? | `blood test tasks_tests.blood` |
| `json_tests.blood` | Does `@derive(std.Json)` write the reference's JSON line, with a key that is absent in one case and `null` in another? | `blood test json_tests.blood` |
| `signals.blood` | Can Ctrl-C and SIGTERM arrive as events in the same wait as the sockets? | `blood build exp.signals.main -o build/signals`, run it, and send the signal |
| `bind.blood` | Can a client socket be bound to a chosen source port before it connects? | `blood run exp.bind.main -- SERVER_PORT SOURCE_PORT` |
| `sendfull.blood` | What does a write report when the peer has stopped reading and the send buffer is full? | `blood run exp.sendfull.main` |
| `term/` | Does the native terminal package resolve at the pinned version, and can a graph be drawn cell by cell and read back without a terminal? | `cd term && blood test` |

## Known rough edges

These are experiments, kept as they were when they answered their question.

- `tcp.blood` writes its NULL call by hand and reads replies with a simple parser that
  assumes each reply arrives whole. Against a server that fragments its replies
  (`fakenfs --fragment-replies`) its arithmetic underflows and the program stops with exit
  status 101. That is Blood's checked arithmetic doing its job on code that was never meant
  to handle the case; the product's record assembler does, and is tested for it.
- `signals.blood` and `bind.blood` print to standard error, because `std.sys.Stdio` has
  `eprintln` and no `println`, and for an experiment the difference does not matter.
- `term/package.lock` pins the terminal package and its two dependencies by commit and hash.
  It was made with `blood pkg lock --offline`: the packages ship with the toolchain.
