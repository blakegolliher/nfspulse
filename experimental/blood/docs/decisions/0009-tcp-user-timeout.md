# 0009. `TCP_USER_TIMEOUT` through the foreign-call service

State: the approach is **approved by the project owner**
([0012](0012-owner-decisions-for-beta.md), decision 5): Blood's native interface to the
operating system where possible, and a narrowly scoped, documented foreign-call permission
where not. Nothing of it is built: the program does not set the option yet and has no
foreign code. Phase A2 implements it.

## Problem

When a server vanishes without closing its connection (power loss, a cut cable, a moved
address), the client's sends go unacknowledged and the kernel keeps retransmitting, by
default for many minutes. The reference sets `TCP_USER_TIMEOUT` to the probe timeout so that
the kernel gives the connection up, the prober notices, and reconnecting begins. Without it
the probes are still lost at their deadlines, one by one, but the connection is never
declared dead and no new one is opened.

The brief allows foreign code only narrowly: after showing that the native capability is
missing, weighing alternatives, writing the justification down, keeping it small and
isolated, and testing the boundary.

## Relevant Rust implementation

`src/connection.rs`: `socket.set_tcp_user_timeout(Some(self.timeout))` through the `socket2`
crate (which the reference added for this option), with a test that reads the option back.

## Blood-native alternatives

1. **Do without the option** and let the prober decide that a connection is dead: for
   instance, give it up after some number of consecutive losses. Pure Blood, but it changes
   when a reconnect happens, which a user can see, and it guesses at what the kernel knows.
2. **`std.sys.Net`**: it has calls for the options it uses itself (`set_nonblocking`,
   `set_v6_only`, `set_mark`, `set_broadcast`) and none for this one. *This is the missing
   native capability.*
3. **`std.os.set_option(fd, level, name, value)`**: a general `setsockopt` in the standard
   library. It needs the `std.os.Libc` service, and a package that uses that service must
   declare `ffi: Ffi {}` in its manifest. No C source, no foreign declaration and no unsafe
   block of our own.
4. Wait for a later Blood version to add the option to `std.sys.Net`.

## Selected approach

Proposed: alternative 3, isolated in one function of one file (`connection.blood`), which is
the only place that names `std.os.Libc`:

```blood
/// Linux's TCP_USER_TIMEOUT (include/uapi/linux/tcp.h).
priv const TCP_USER_TIMEOUT: i32 = 18

std.os.set_option(fd, std.os.IPPROTO_TCP, TCP_USER_TIMEOUT, timeout_ms)
```

A failure to set the option is a failure to connect, as in the reference.

## Reasoning

The option is part of how the product behaves when a server dies, which is the moment a
monitoring tool exists for. Replacing it with a heuristic (alternative 1) would be a feature
change. Alternative 3 is the smallest thing that keeps the behaviour: one call that the
standard library already wraps, with one constant from the kernel's headers.

## Tradeoffs

The product's manifest gains `ffi: Ffi {}`, so it can no longer say "no foreign code" in one
line. The constant 18 is Linux's; the program is for Linux only, as the reference is.

## Evidence

`experiments/tcp.blood` sets the option this way and runs against the fake server. The
experiment does not read the option back.

## Known limitations

Not yet tested at the boundary. Milestone 2 must add: reading the option back
(`getsockopt`), as the reference's test does; and a run against a peer that stops
acknowledging, to see the connection fail after the timeout. Whether the simulated network
can stand in for this was not examined; most likely it cannot, and the test needs a real
socket.

## Conditions to revisit

If a later Blood version gives `std.sys.Net` a call for the option (then the `ffi` block
goes away again); or if the project owner prefers alternative 1 as a deliberate change.
