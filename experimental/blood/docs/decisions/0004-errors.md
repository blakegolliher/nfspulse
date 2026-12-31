# 0004. Failures as typed rows, converted where a layer ends

State: accepted.

## Problem

A probe can go wrong in many ways that must stay apart: the server refused the call (an
error reply, the connection is fine), the reply was not RPC (the connection is useless), the
kernel reported an I/O error, the server closed the connection. Each ends in a different
outcome and a different sentence for the user. The sentences are part of the product.

## Relevant Rust implementation

Each module has an error enum with `Display` (`XdrError`, `RpcError`, `Rejection`,
`ConnectError`, ...). `From` implementations and `?` convert on the way up. The prober turns
errors into note strings early: an error reply's sample carries its reason as text.

## Blood-native alternatives

1. `Result<T, E>` values and matching, as in Rust.
2. Failure rows: a function declares `fails { E }`; `?` passes a failure on, `catch` converts
   it, `try` turns it into a `Result` where it is handled.
3. One program-wide error type.

## Selected approach

Alternative 2, with these rules:

- Each layer has its own failure type: `xdr.Error`, `rpc.Malformed` and `rpc.RecordTooLarge`,
  `nfs3.Malformed`, `prober.LinkLoss`, `headless.Failure`, and `cli.Usage` from the library.
- A layer converts the failures of the layer below at the call that goes down
  (`catch { cause => fail Malformed.Xdr { cause } }`), keeping the cause as a field. No
  failure of a lower layer appears in a higher layer's signature.
- A refusal by the server is not a failure. `decode_reply` returns it as a value
  (`Verdict.Refused { why }`), because a well-formed refusal is a successful decode.
- Inside the probe loop, everything that ends the connection is one variant of `LinkLoss`.
  The loop fails with it from wherever it happens; `converse` is the only handler.
- A sample carries a typed reason (`Refusal`), not text. Text is made by `message()` at the
  edge of the program.

## Reasoning

The failure row is checked by the compiler both ways: a function cannot fail with something
it did not declare, and a caller cannot forget a declared failure. With one handler for
`LinkLoss`, "every call in flight is lost when the connection is" is written once, and no
path out of the loop can skip it. Typed reasons let the tests compare values, and let the
summary count distinct reasons without comparing strings.

## Tradeoffs

Conversions are explicit at each layer boundary, which is a line of code where Rust's `?`
with `From` needs none. A `catch` arm cannot name the type it catches, so two different
failures from one expression must be caught at two calls; in two places the code is
arranged around that.

## Evidence

The reference's sentences are reproduced exactly: 250 decoded replies, of which about 110
are malformed in different ways, give the same text as the reference
(`reference_vectors_tests.blood`); the text of each `LinkLoss` and `Refusal` is tested in
`prober_tests.blood`.

## Known limitations

The operating system's reason in a sentence is worded by Blood's `IoError`, not by Rust's
`io::Error`: `Connection refused`, where the reference prints
`Connection refused (os error 111)`. See [compatibility.md](../compatibility.md).

## Conditions to revisit

If milestone 2's reconnecting state machine needs to tell kinds of link loss apart for its
back-off (the reference does, for "out of reach" against "refused"): then `LinkLoss` gets a
method that classifies, not a second type.
