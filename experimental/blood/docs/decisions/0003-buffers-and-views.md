# 0003. Protocol code over reused buffers and borrowed views

State: accepted.

## Problem

Every probe encodes one call and decodes one reply. That path lies between the two clock
readings of a latency, or next to them, and it runs up to a thousand times a second for each
endpoint. It should not allocate, and it must not be possible to read a reply's bytes after
the buffer that holds them has been reused.

## Relevant Rust implementation

`src/xdr.rs` has an `XdrWriter` that owns a `Vec<u8>` and an `XdrReader` over a slice.
`encode_call` returns a new `Vec<u8>` for each call. `RecordAssembler::next_record` returns
a new `Vec<u8>` for each record. `decode_reply` borrows from that record with a lifetime
(`Reply<'record>`).

## Blood-native alternatives

1. Own reader and writer types, as in the reference.
2. Free functions over the standard library's `std.bytes.Bytes` (a growable buffer with
   big-endian pushes) and `std.bytes.Reader` (a cursor over a view), returning views (`[u8]`)
   where the reference returns owned vectors.

## Selected approach

Alternative 2.

- `xdr.blood` is a handful of functions: `put_opaque(mut out, data)`, `u32(mut r)`,
  `u64(mut r)`, `opaque(mut r, maximum)`, `finish(r)`. Integers are written with the
  standard `push_u32_be`.
- `rpc.encode_call(mut out, ...)` appends one complete record to a buffer the caller owns and
  reuses. The record mark and the credential's length are written as placeholders and patched
  when the lengths are known.
- `rpc.Assembler` owns two buffers for its whole life (received bytes, and the record being
  assembled) and `next()` lends the finished record as a view that is valid until the next
  call.
- `rpc.decode_reply(record)` returns a `Reply` whose results are a view into `record`.

## Reasoning

The standard types already do what the reference's own types do, so own types would be code
without a purpose. Lending views instead of returning vectors removes both allocations from
each probe, and the borrow is checked: the compiler refuses code that keeps a record across
the next call to the assembler.

## Tradeoffs

The interfaces are a little less convenient than "returns a `Vec`": the caller owns the
request buffer and must clear it, and a record must be used before the next one is asked
for. A view that comes through a local reader cannot be returned at all (the compiler's
`view_escapes`), which shaped `decode_reply`: it cuts the results from its parameter at the
reader's position instead of asking the reader for the rest.

## Evidence

`rpc_tests.blood` tests the lent record and the reuse of its buffer by the next call.
100 calls, 250 replies and 89 streams from the reference's own functions give the
same bytes, the same records and the same errors (`reference_vectors_tests.blood`).

## Known limitations

That a probe allocates nothing between its clock readings follows from reading the code. No
test measures it. `blood profile` may be able to; that was not tried.

## Conditions to revisit

If milestone 3's longer calls (a path of up to 1024 bytes for MOUNT) make the placeholder
patching awkward; or if a profile shows an allocation in the path.
