#!/usr/bin/env python3
"""Checks that the tests can fail: plants one defect at a time and expects `blood test` to notice.

A test suite that passes says little unless it would have failed for wrong code. Each entry
below is one defect: a file, the text to replace, and what to put in its place. For each, the
package is copied to a scratch directory, the defect is planted in the copy, and the tests run
there. The sources in this directory are never changed.

    scripts/mutation-check.py                   # every defect
    scripts/mutation-check.py flights prober    # only the defects in files whose name contains one of these
    scripts/mutation-check.py --named TEXT      # only the defects whose name contains TEXT; may be given several times
    scripts/mutation-check.py --jobs 1          # one defect at a time; the default is two side by side
    scripts/mutation-check.py --whole           # the whole suite for every defect, as before phase A2
    scripts/mutation-check.py --plant-only      # only check that every defect can still be planted

Exit status 0 if every defect was caught, 1 if one survived or hung, 2 if a defect could not be
planted because its text is no longer in the source, or is there more than once (then this list
needs an update). A defect that the compiler refuses is counted apart: it is caught, but it
says nothing about the tests.

The whole suite takes about a minute, which is too long for some hundreds of defects. So the
tests that are written for the file with the defect run first (`TESTS_FOR`), and a defect that
one of them catches is caught. Only a defect that gets past them is run against the whole
suite, and only one that gets past that has SURVIVED. What this leaves out: a defect that its
own tests catch is not shown to the other tests, so a test elsewhere that it would have hung
is not seen. `--whole` shows every defect to every test.

A defect must be caught by a test that fails, not by a clock that runs out. A run that does not
end within the time limit, or in which the test runner had to stop a test after its own limit
of 30 seconds, gets the verdict HUNG and fails the check. On the simulated clock a wrong loop
can wait for ever at one instant; the watchdog of src/watch_tests.blood turns that into a test
failure within seconds, and HUNG says that some loop got past it.

The time limit is for one run of `blood test`. It was 120 seconds while the suite took 25, and
is 300 now that the suite takes 60 and two runs share the machine's two processors.

The whole list, two defects side by side on two processors, took 84 minutes for 442 defects on
2027-01-01. It is a job for the background. The sources must not change while it runs: each
defect is planted in a fresh copy of them.
"""

import argparse
import concurrent.futures
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TIME_LIMIT_SECONDS = 300

# The tests that are written for each source file, in the order they are tried: a list of runs
# of `blood test`, each with the test files of that run. The whole suite follows them.
TESTS_FOR = {
    "src/xdr.blood": [["xdr"]],
    "src/rpc.blood": [["rpc", "reference_vectors"]],
    "src/portmap.blood": [["portmap", "export_vectors"]],
    "src/mount.blood": [["mount", "export_vectors"]],
    "src/nfs3.blood": [["nfs3", "export_vectors"]],
    "src/identity.blood": [["identity"]],
    "src/connection.blood": [["connection"], ["reactor", "reactor_a2"]],
    "src/root_handle.blood": [["root_handle"]],
    "src/schedule.blood": [["schedule", "statistics_vectors"]],
    "src/flights.blood": [["flights"]],
    "src/prober.blood": [["prober"]],
    "src/endpoint.blood": [["endpoint", "prober", "export"], ["reactor", "reactor_a2"]],
    "src/reactor.blood": [["reactor", "reactor_a2"], ["export"]],
    "src/handshake.blood": [["handshake"], ["reactor_a2"]],
    "src/capacity.blood": [["capacity"]],
    "src/histogram.blood": [["histogram", "statistics_vectors"]],
    "src/summary.blood": [["summary", "statistics_vectors"]],
    "src/layers.blood": [["layers", "statistics_vectors"]],
    "src/outbox.blood": [["outbox"], ["headless"]],
    "src/sockopt.blood": [["sockopt"]],
    "src/headless.blood": [["headless"]],
    "src/options.blood": [["options"]],
}

# The counting of one RPC probe and of one handshake in summary.blood, which several defects
# below rearrange.
RPC_COUNTED = (
    "    t.probes += 1\n"
    "    if sample.sent_late { t.late_sends += 1 }\n"
    "    match sample.outcome {\n"
    "        .Answered { latency_ns } => t.record_latency(latency_ns),\n"
    "        .Lost => t.lost += 1,\n"
    "        .ErrorReply { .. } => t.error_replies += 1,\n"
)
HANDSHAKE_COUNTED = (
    "    t.probes += 1\n"
    "    if sample.sent_late { t.late_sends += 1 }\n"
    "    match sample.outcome {\n"
    "        .Answered { latency_ns } => t.record_latency(latency_ns),\n"
    "        .Lost => t.lost += 1,\n"
    "        .Refused => t.error_replies += 1,\n"
)

# (name, file, old text, new text). The old text must occur exactly once in the file.
DEFECTS = [
    # --- xdr.blood ---
    ("xdr: opaque written without padding", "src/xdr.blood",
     "    out.resize(out.len() + (padded_len(data.len()) - data.len()), 0)\n", ""),
    ("xdr: length limit off by one", "src/xdr.blood",
     "if length > maximum {", "if length > maximum + 1 {"),
    ("xdr: padding not consumed", "src/xdr.blood",
     "let .Some(data_and_padding) = r.take(padded) else {", "let .Some(data_and_padding) = r.take(length) else {"),
    ("xdr: padding returned with the data", "src/xdr.blood",
     "    data_and_padding[0..length]\n", "    data_and_padding\n"),
    ("xdr: trailing bytes accepted", "src/xdr.blood",
     "    if r.remaining() != 0 {\n        fail Error.TrailingBytes", "    if r.remaining() > 4 {\n        fail Error.TrailingBytes"),
    ("xdr: padding rounds down", "src/xdr.blood",
     "(length + (BLOCK - 1)) / BLOCK * BLOCK", "length / BLOCK * BLOCK"),

    # --- rpc.blood ---
    ("rpc: record mark without the last-fragment flag", "src/rpc.blood",
     "out.put_u32_be(mark_at, LAST_FRAGMENT_FLAG | length.to_u32())", "out.put_u32_be(mark_at, length.to_u32())"),
    ("rpc: record mark counts itself", "src/rpc.blood",
     "let length = out.len() - mark_at - RECORD_MARK_SIZE", "let length = out.len() - mark_at"),
    ("rpc: RPC version 3 in calls", "src/rpc.blood",
     "priv const RPC_VERSION: u32 = 2", "priv const RPC_VERSION: u32 = 3"),
    ("rpc: procedure and version swapped", "src/rpc.blood",
     "    out.push_u32_be(procedure.version)\n    out.push_u32_be(procedure.number)\n",
     "    out.push_u32_be(procedure.number)\n    out.push_u32_be(procedure.version)\n"),
    ("rpc: uid and gid swapped", "src/rpc.blood",
     "            out.push_u32_be(auth.uid)\n            out.push_u32_be(auth.gid)\n",
     "            out.push_u32_be(auth.gid)\n            out.push_u32_be(auth.uid)\n"),
    ("rpc: credential length counts its own field", "src/rpc.blood",
     "let length = out.len() - length_at - 4", "let length = out.len() - length_at"),
    ("rpc: no group count in the credential", "src/rpc.blood",
     "            // section 4.13). The count is zero.\n            out.push_u32_be(0)\n",
     "            // section 4.13). The count is zero.\n"),
    ("rpc: machine name limit off by one", "src/rpc.blood",
     "if machine_name.len() > MAX_MACHINE_NAME_LENGTH {", "if machine_name.len() > MAX_MACHINE_NAME_LENGTH + 1 {"),
    ("rpc: XID does not advance", "src/rpc.blood",
     "s.next = s.next.wrapping_add(1)", "s.next = s.next.wrapping_add(0)"),
    ("rpc: seed ignores the process", "src/rpc.blood",
     "nanoseconds ^ seconds ^ std.u32.rotate_left(process_id, 16)", "nanoseconds ^ seconds"),
    ("rpc: seed ignores the seconds", "src/rpc.blood",
     "nanoseconds ^ seconds ^ std.u32.rotate_left(process_id, 16)", "nanoseconds ^ std.u32.rotate_left(process_id, 16)"),
    ("rpc: process identifier not rotated", "src/rpc.blood",
     "std.u32.rotate_left(process_id, 16)", "process_id"),
    ("rpc: a call is taken for a reply", "src/rpc.blood",
     "    if message_type != MESSAGE_TYPE_REPLY {\n        fail Malformed.NotAReply { message_type }\n    }\n", ""),
    ("rpc: denied and accepted swapped", "src/rpc.blood",
     "priv const REPLY_STATUS_ACCEPTED: u32 = 0\npriv const REPLY_STATUS_DENIED: u32 = 1",
     "priv const REPLY_STATUS_ACCEPTED: u32 = 1\npriv const REPLY_STATUS_DENIED: u32 = 0"),
    ("rpc: verifier body not skipped", "src/rpc.blood",
     "    let _verifier_body = nfspulse.xdr.opaque(mut r, MAX_AUTH_BODY_LENGTH) catch { cause => fail Malformed.Xdr { cause } }\n",
     "    let _verifier_body = word(mut r)?\n"),
    ("rpc: verifier limit of 404 bytes", "src/rpc.blood",
     "pub const MAX_AUTH_BODY_LENGTH: u64 = 400", "pub const MAX_AUTH_BODY_LENGTH: u64 = 404"),
    ("rpc: PROG_UNAVAIL read as PROC_UNAVAIL", "src/rpc.blood",
     "        ACCEPT_STATUS_PROGRAM_UNAVAILABLE => Rejection.ProgramUnavailable,", "        ACCEPT_STATUS_PROGRAM_UNAVAILABLE => Rejection.ProcedureUnavailable,"),
    ("rpc: GARBAGE_ARGS read as SYSTEM_ERR", "src/rpc.blood",
     "        ACCEPT_STATUS_GARBAGE_ARGUMENTS => Rejection.GarbageArguments,", "        ACCEPT_STATUS_GARBAGE_ARGUMENTS => Rejection.SystemError,"),
    ("rpc: mismatch versions swapped", "src/rpc.blood",
     "            Rejection.ProgramMismatch { lowest, highest }", "            Rejection.ProgramMismatch { lowest: highest, highest: lowest }"),
    ("rpc: trailing bytes after a rejection accepted", "src/rpc.blood",
     "    end(r)?\n    why\n", "    why\n"),
    ("rpc: trailing bytes after an unexecuted call accepted", "src/rpc.blood",
     "    end(r)?\n    .Some(why)\n", "    .Some(why)\n"),
    ("rpc: results start one word early", "src/rpc.blood",
     ".None => Verdict.Executed { results: record[r.pos()..record.len()] },",
     ".None => Verdict.Executed { results: record[r.pos() - 4..record.len()] },"),
    ("rpc: only AUTH_TOOWEAK suggests a reserved port", "src/rpc.blood",
     "    r is .AuthenticationError { .. }\n", "    r is .AuthenticationError { status: 5 }\n"),
    ("rpc: record limit off by one", "src/rpc.blood",
     "if record_size > MAX_RECORD_SIZE {", "if record_size > MAX_RECORD_SIZE + 1 {"),
    ("rpc: record limit checks one fragment only", "src/rpc.blood",
     "let record_size = a.record.len() + fragment_length", "let record_size = fragment_length"),
    ("rpc: last-fragment flag read as length", "src/rpc.blood",
     "let fragment_length = (mark & FRAGMENT_LENGTH_MASK).to_u64()", "let fragment_length = mark.to_u64()"),
    ("rpc: every fragment ends its record", "src/rpc.blood",
     "let is_last_fragment = (mark & LAST_FRAGMENT_FLAG) != 0", "let is_last_fragment = true"),
    ("rpc: lent record not dropped", "src/rpc.blood",
     "    if a.lent {\n        a.record.clear()\n        a.lent = false\n    }\n", ""),
    ("rpc: fragment data includes its mark", "src/rpc.blood",
     "a.record.push_bytes(a.unparsed.view_range(a.used + RECORD_MARK_SIZE, fragment_end))",
     "a.record.push_bytes(a.unparsed.view_range(a.used, fragment_end))"),
    # The assembler keeps the bytes it has used up until it runs out of whole fragments.
    ("rpc: the bytes used up count as held back", "src/rpc.blood",
     "a.unparsed.len() - a.used + (if a.lent", "a.unparsed.len() + (if a.lent"),
    ("rpc: the bytes used up are dropped and still counted as used up", "src/rpc.blood",
     "    a.unparsed.consume(a.used)\n    a.used = 0\n", "    a.unparsed.consume(a.used)\n"),
    ("rpc: the bytes used up are forgotten, not dropped", "src/rpc.blood",
     "    a.unparsed.consume(a.used)\n    a.used = 0\n", "    a.used = 0\n"),
    ("rpc: the end of a fragment is counted from the start of the buffer", "src/rpc.blood",
     "let fragment_end = a.used + RECORD_MARK_SIZE + fragment_length", "let fragment_end = RECORD_MARK_SIZE + fragment_length"),
    ("rpc: the record mark is read at the start of the buffer", "src/rpc.blood",
     "std.bytes.Reader.new(a.unparsed.view_range(a.used, a.unparsed.len()))",
     "std.bytes.Reader.new(a.unparsed.view_range(0, a.unparsed.len()))"),
    ("rpc: a new stream starts where the old one was used up to", "src/rpc.blood",
     "    a.lent = false\n    a.used = 0\n}", "    a.lent = false\n}"),

    # --- nfs3.blood ---
    ("nfs3: NULL is procedure 1", "src/nfs3.blood",
     "priv const PROCEDURE_NULL: u32 = 0", "priv const PROCEDURE_NULL: u32 = 1"),
    ("nfs3: program 100005", "src/nfs3.blood",
     "priv const PROGRAM: u32 = 100003", "priv const PROGRAM: u32 = 100005"),
    ("nfs3: NULL results not checked", "src/nfs3.blood",
     "    nfspulse.xdr.finish(std.bytes.Reader.new(results)) catch { cause => fail Malformed.Xdr { cause } }\n", ""),

    # --- schedule.blood ---
    ('schedule: every endpoint starts at the same moment', 'src/schedule.blood',
     '    interval_ns / 2 / endpoints * position\n',
     '    interval_ns / 2 / endpoints * position * 0\n'),
    ('schedule: the endpoints are spread over the whole interval', 'src/schedule.blood',
     '    interval_ns / 2 / endpoints * position\n',
     '    interval_ns / endpoints * position\n'),
    ('schedule: the stagger is rounded after multiplying', 'src/schedule.blood',
     '    interval_ns / 2 / endpoints * position\n',
     '    interval_ns * position / 2 / endpoints\n'),
    ("schedule: slots drift by the time they are taken", "src/schedule.blood",
     "    s.next_offset_ns += s.interval_ns\n", "    s.next_offset_ns = now_ns - s.start_ns + s.interval_ns\n"),
    ("schedule: a slot is due one nanosecond early", "src/schedule.blood",
     "if slot.due_ns > now_ns { return .None }", "if slot.due_ns > now_ns + 1 { return .None }"),
    ("schedule: a slot is due one nanosecond late", "src/schedule.blood",
     "if slot.due_ns > now_ns { return .None }", "if slot.due_ns >= now_ns { return .None }"),
    ("schedule: first offset ignored", "src/schedule.blood",
     "        next_offset_ns: timetable.first_offset_ns,\n", "        next_offset_ns: 0,\n"),
    ("schedule: one slot too many", "src/schedule.blood",
     "    if s.remaining == .Some(0) { return .None }\n    .Some(Slot {", "    if s.remaining == .None { return .None }\n    .Some(Slot {"),
    ("schedule: slot numbers do not advance", "src/schedule.blood",
     "    s.next_number += 1\n", ""),
    ("schedule: a handshake is due with its endpoint's NULL probe", "src/schedule.blood",
     "    part * position + part / 2\n", "    part * position\n"),
    ("schedule: a handshake is due with the next endpoint's NULL probe", "src/schedule.blood",
     "    part * position + part / 2\n", "    part * position + part\n"),
    ("schedule: the handshakes are spread over the whole interval", "src/schedule.blood",
     "    let part = interval_ns / 2 / endpoints\n", "    let part = interval_ns / endpoints\n"),

    # --- flights.blood ---
    # The ring of phase A1 is a ledger of chunks now, so the defects of growing and shrinking
    # a ring are replaced by those of chunks, their table, and calls that are doomed.
    ("flights: an XID that was used up without a call goes to the next call", "src/flights.blood",
     "    f.seat_next(Seat { flight: NO_FLIGHT, open: false })\n    f.tidy(1)\n", ""),
    ("flights: the seat of an XID without a call is not given back at once", "src/flights.blood",
     "    f.tidy(1)\n", ""),
    ("flights: emptied chunks are never given back", "src/flights.blood",
     "        if f.oldest_seq & (CHUNK_SEATS - 1) == 0 { f.give_back_chunk(place) }\n", ""),
    ("flights: the table of chunks shrinks while several chunks are in use", "src/flights.blood",
     "if f.count == 0 && f.chunks.len() > FIRST_TABLE {",
     "if f.count <= 2 * CHUNK_SEATS && f.chunks.len() > FIRST_TABLE {"),
    ('flights: the most in use is not kept', 'src/flights.blood',
     '    if f.count > f.peak { f.peak = f.count }\n',
     '    f.peak = f.count\n'),
    ("flights: the most chunks is not kept", "src/flights.blood",
     "if f.allocated > f.peak_allocated { f.peak_allocated = f.allocated }",
     "f.peak_allocated = f.allocated"),
    ("flights: the chunks for a number of calls leave out the spare one", "src/flights.blood",
     "(calls + CHUNK_SEATS - 1) / CHUNK_SEATS + 2", "(calls + CHUNK_SEATS - 1) / CHUNK_SEATS + 1"),
    ("flights: the chunks for a number of calls are rounded down", "src/flights.blood",
     "(calls + CHUNK_SEATS - 1) / CHUNK_SEATS + 2", "calls / CHUNK_SEATS + 2"),
    ("flights: the table for a number of chunks is one doubling short", "src/flights.blood",
     "    while places < chunks { places = places * 2 }\n",
     "    while places * 2 < chunks { places = places * 2 }\n"),
    ('flights: the bytes for a number of calls leave out the table', 'src/flights.blood',
     'chunks * chunk_bytes() + table_bytes(table_places_for(chunks))',
     'chunks * chunk_bytes()'),
    ('flights: the most bytes leave out the table that is being replaced', 'src/flights.blood',
     'retained_bytes_for(calls) + (if places > FIRST_TABLE { table_bytes(places / 2) } else { 0 })',
     'retained_bytes_for(calls)'),
    ('flights: the most bytes count a smaller table before the first', 'src/flights.blood',
     'if places > FIRST_TABLE { table_bytes(places / 2) }',
     'if true { table_bytes(places / 2) }'),
    ('flights: two tables at once are not noted', 'src/flights.blood',
     '    f.note_bytes(table_bytes(old_places * 2))\n',
     ''),
    ('flights: a new chunk is not noted in the most bytes', 'src/flights.blood',
     '            f.note_bytes(0)\n',
     ''),
    ('flights: the most bytes are the last', 'src/flights.blood',
     'if bytes > f.peak_bytes { f.peak_bytes = bytes }',
     'f.peak_bytes = bytes'),
    ("flights: replies matched by order, not by XID", "src/flights.blood",
     "    let age = xid.raw.wrapping_sub(f.oldest_xid).to_u64()\n", "    let age = 0u64\n"),
    ("flights: an answered call can be answered again", "src/flights.blood",
     "    if !f.chunks[place][at].open { return .None }\n", ""),
    ("flights: a reply answers a call of the connection before", "src/flights.blood",
     "    if age < f.doomed { return .None }\n", ""),
    ("flights: a call is overdue one nanosecond late", "src/flights.blood",
     "if f.doomed == 0 && now_ns < flight.deadline_ns { return .Nothing }",
     "if f.doomed == 0 && now_ns <= flight.deadline_ns { return .Nothing }"),
    ("flights: overdue calls never leave", "src/flights.blood",
     "if f.doomed == 0 && now_ns < flight.deadline_ns { return .Nothing }",
     "if f.doomed == 0 { return .Nothing }"),
    ("flights: a call of a lost connection waits for its deadline", "src/flights.blood",
     "if f.doomed == 0 && now_ns < flight.deadline_ns { return .Nothing }",
     "if now_ns < flight.deadline_ns { return .Nothing }"),
    ("flights: a lost connection takes no call with it", "src/flights.blood",
     "    f.doomed = f.count\n", ""),
    ("flights: a lost connection spares its newest call", "src/flights.blood",
     "    f.doomed = f.count\n", "    f.doomed = f.count.saturating_sub(1)\n"),
    ("flights: a seat of a lost connection that is given back stays counted", "src/flights.blood",
     "        if f.doomed > 0 { f.doomed -= 1 }\n", ""),
    ("flights: calls of a lost connection are not due at once", "src/flights.blood",
     "    if f.doomed > 0 { return .Some(0) }\n", ""),
    ("flights: seats to give back are not due at once", "src/flights.blood",
     "    if !f.chunks[place][at].open { return .Some(0) }\n", ""),
    ("flights: a wider table keeps the chunks at their old places", "src/flights.blood",
     "wider[number & (old_places * 2 - 1)] = std.mem.take(mut f.chunks[number & (old_places - 1)])",
     "wider[number & (old_places - 1)] = std.mem.take(mut f.chunks[number & (old_places - 1)])"),
    ("flights: the table is widened a chunk too late", "src/flights.blood",
     "if span > f.chunks.len() { f.widen_table() }", "if span > f.chunks.len() + 1 { f.widen_table() }"),
    ("flights: the place of a chunk ignores that the table has grown", "src/flights.blood",
     "(seq / CHUNK_SEATS) & (f.chunks.len() - 1)", "(seq / CHUNK_SEATS) & (FIRST_TABLE - 1)"),
    ("flights: a table that shrinks puts the chunk of the next seat at its first place", "src/flights.blood",
     "small[(f.oldest_seq / CHUNK_SEATS) & (FIRST_TABLE - 1)] = std.mem.take(mut f.chunks[place])",
     "small[0] = std.mem.take(mut f.chunks[place])"),
    ("flights: a chunk is allocated while a spare one is kept", "src/flights.blood",
     "        if f.spare.len() == 0 {\n            f.chunks[place] = Vec.filled(",
     "        if true {\n            f.chunks[place] = Vec.filled("),
    ("flights: a chunk that is freed stays counted", "src/flights.blood",
     "        f.allocated -= 1\n", ""),
    ("flights: XID of the oldest does not advance", "src/flights.blood",
     "        f.oldest_xid = f.oldest_xid.wrapping_add(1)\n", ""),
    ("flights: the XID of the oldest call is one too high", "src/flights.blood",
     "nfspulse.rpc.Xid { raw: f.oldest_xid }", "nfspulse.rpc.Xid { raw: f.oldest_xid.wrapping_add(1) }"),
    ("flights: the next XID ignores the seats in use", "src/flights.blood",
     "nfspulse.rpc.Xid { raw: f.oldest_xid.wrapping_add(f.count.to_u32()) }", "nfspulse.rpc.Xid { raw: f.oldest_xid }"),
    ("flights: the seat of an answered call is not given back at once", "src/flights.blood",
     "    f.open_count -= 1\n    f.tidy(CHUNK_SEATS)\n    .Some(flight)\n",
     "    f.open_count -= 1\n    .Some(flight)\n"),
    ("flights: the seat of a call that is given up is not given back at once", "src/flights.blood",
     "    f.open_count -= 1\n    f.tidy(CHUNK_SEATS)\n    .GivenUp { flight }\n",
     "    f.open_count -= 1\n    .GivenUp { flight }\n"),
    ("flights: seats are given back without a limit", "src/flights.blood",
     "if f.count == 0 || given_back == most { break }", "if f.count == 0 { break }"),
    ("flights: seats are given back while their calls are open", "src/flights.blood",
     "        if f.chunks[place][f.oldest_seq & (CHUNK_SEATS - 1)].open { break }\n", ""),
    # Not planted: "the table of chunks never goes back to its first size". Nothing outside
    # the ledger can see how many places its table has: `seats` counts the chunks.

    # --- prober.blood ---
    ("prober: a late reply counts", "src/prober.blood",
     "    if received_ns > flight.deadline_ns { return .Lost }\n", ""),
    ("prober: a reply at the deadline is lost", "src/prober.blood",
     "if received_ns > flight.deadline_ns { return .Lost }", "if received_ns >= flight.deadline_ns { return .Lost }"),
    ("prober: latency from the scheduled time, not the write", "src/prober.blood",
     ".None => .Answered { latency_ns: received_ns - flight.sent_ns },", ".None => .Answered { latency_ns: received_ns - flight.scheduled_ns },"),
    ("prober: a refusal counts as an answer", "src/prober.blood",
     ".Refused { why } => return .ErrorReply { why: .Rejected { kind: flight.kind, why } },", ".Refused { .. } => return .Answered { latency_ns: received_ns - flight.sent_ns },"),
    ("prober: NULL results not checked", "src/prober.blood",
     ".Err(why) => .ErrorReply { why: .BadResults { why } },",
     ".Err(why) => .Answered { latency_ns: received_ns - flight.sent_ns },"),
    ("prober: overdue probes are always sent", "src/prober.blood",
     "    now_ns.saturating_sub(due_ns) > timeout_ns\n", "    false\n"),
    ("prober: too late one nanosecond early", "src/prober.blood",
     "    now_ns.saturating_sub(due_ns) > timeout_ns\n", "    now_ns.saturating_sub(due_ns) >= timeout_ns && now_ns != due_ns\n"),
    ("prober: late sends are not flagged", "src/prober.blood",
     "    sent_ns.saturating_sub(due_ns) > LATE_SEND_THRESHOLD_NS\n", "    false\n"),
    ("prober: a send is late at the threshold", "src/prober.blood",
     "    sent_ns.saturating_sub(due_ns) > LATE_SEND_THRESHOLD_NS\n", "    sent_ns.saturating_sub(due_ns) >= LATE_SEND_THRESHOLD_NS\n"),
    ("prober: a late refusal is an error reply", "src/prober.blood",
     "    if received_ns > flight.deadline_ns { return .Lost }\n", "    if received_ns > flight.deadline_ns && verdict is .Executed { .. } { return .Lost }\n"),
    # "probes after a lost connection are lost at once" was a defect of the prober's own loop.
    # The loop is the reactor's now, and the defect is the endpoint's, below.

    # --- endpoint.blood: which slots are sent, and what becomes of the others ---
    ("endpoint: an overdue probe that is not sent is not late", "src/endpoint.blood",
     "            // with a connection or without one.\n            e.report(next, true, .Lost, .None, mut out)", "            // with a connection or without one.\n            e.report(next, false, .Lost, .None, mut out)"),
    ("endpoint: a probe without a connection counts as late", "src/endpoint.blood",
     "        } else {\n            e.report(next, false, .Lost, .None, mut out)\n        }", "        } else {\n            e.report(next, true, .Lost, .None, mut out)\n        }"),
    ('endpoint: without a connection, a probe far behind is not late', 'src/endpoint.blood',
     '} else if nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {',
     '} else if e.state() == .Up && nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {'),
    # With a connection, a slot that the batch's reading lets through is stopped by the reading
    # before its write. What tells the two apart is the count of slots that grew too old.
    ('endpoint: a slot far behind is found out only before its write', 'src/endpoint.blood',
     '} else if nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {',
     '} else if e.state() != .Up && nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {'),
    ('endpoint: slots that came due during an attempt to connect are judged by their age', 'src/endpoint.blood',
     'if slot.due_ns <= e.spared_until_ns {',
     'if slot.due_ns <= 0 {'),
    ("endpoint: an attempt in progress spares nothing", "src/endpoint.blood",
     "    if e.state() == .Connecting || e.state() == .Waiting { e.spared_until_ns = now_ns }\n", "    if e.state() == .Waiting { e.spared_until_ns = now_ns }\n"),
    ("endpoint: a new connection spares nothing", "src/endpoint.blood",
     "    e.spared_until_ns = std.sys.Clock.now()\n    out.push(Event { endpoint: e.index, what: .Connected })\n", "    out.push(Event { endpoint: e.index, what: .Connected })\n"),
    ('endpoint: a failed attempt spares nothing', 'src/endpoint.blood',
     '    e.spared_until_ns = std.sys.Clock.now()\n    e.counters.failed_attempts += 1\n',
     '    e.counters.failed_attempts += 1\n'),
    ('endpoint: each slot of a batch gets a clock reading of its own', 'src/endpoint.blood',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns)',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, std.sys.Clock.now(), e.timeout_ns)'),
    ('endpoint: a batch that goes on in the next turn takes a new clock reading', 'src/endpoint.blood',
     'e.batch_ns = .Some(now_ns)',
     'e.batch_ns = .Some(std.sys.Clock.now())'),
    ("endpoint: a batch goes on when nothing more is due", "src/endpoint.blood",
     "if next.slot.due_ns <= now_ns {\n                    e.batch_ns = .Some(now_ns)", "if next.slot.due_ns > now_ns {\n                    e.batch_ns = .Some(now_ns)"),
    ('endpoint: no limit on the writes of a turn', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN || taken == SLOTS_PER_TURN {',
     'if taken == SLOTS_PER_TURN {'),
    ('endpoint: no limit on the slots of a turn', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN || taken == SLOTS_PER_TURN {',
     'if sends == SENDS_PER_TURN {'),
    ('endpoint: five writes to a turn', 'src/endpoint.blood',
     'pub const SENDS_PER_TURN: u64 = 4', 'pub const SENDS_PER_TURN: u64 = 5'),
    ('endpoint: one slot more to a turn', 'src/endpoint.blood',
     'pub const SLOTS_PER_TURN: u64 = 256', 'pub const SLOTS_PER_TURN: u64 = 257'),
    ('endpoint: a turn cut short by its writes is counted as cut short by its slots', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN { e.counters.sends_cut += 1 } else { e.counters.slots_cut += 1 }',
     'if sends == SENDS_PER_TURN { e.counters.slots_cut += 1 } else { e.counters.sends_cut += 1 }'),
    ('endpoint: turns cut short by their writes are not counted', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN { e.counters.sends_cut += 1 } else', 'if sends == SENDS_PER_TURN { } else'),
    ("endpoint: without a connection the probes are lost before they are due", "src/endpoint.blood",
     "let .Some(next) = e.take_due(now_ns) else { break }", "let .Some(next) = e.take_due(if e.state() == .Down { std.u64.MAX } else { now_ns }) else { break }"),
    ('endpoint: an endpoint that starts down does not try to connect', 'src/endpoint.blood',
     '    if e.state() == .Down && e.address.is_some() { e.retry_ns = .Some(0) }\n', ''),

    # --- endpoint.blood: the clock reading before each write (review finding of phase A1) ---
    ("endpoint: a request is written however old its slot has grown", "src/endpoint.blood",
     "    if nfspulse.prober.is_too_late_to_send(slot.due_ns, sent_ns, e.timeout_ns) {\n        e.counters.stale_slots += 1\n        e.report(next, true, .Lost, .None, mut out)\n        return false\n    }\n", ""),
    ('endpoint: a request is not written when its slot is exactly the timeout behind', 'src/endpoint.blood',
     'if nfspulse.prober.is_too_late_to_send(slot.due_ns, sent_ns, e.timeout_ns) {',
     'if sent_ns.saturating_sub(slot.due_ns) >= e.timeout_ns {'),
    ("endpoint: a slot that has grown too old uses up an XID", "src/endpoint.blood",
     "        e.counters.stale_slots += 1\n        e.report(next, true, .Lost, .None, mut out)\n        return false\n", "        e.counters.stale_slots += 1\n        e.report(next, true, .Lost, .None, mut out)\n        e.flights.skip_xid()\n        return false\n"),
    ("endpoint: a slot that has grown too old has no outcome", "src/endpoint.blood",
     "        e.counters.stale_slots += 1\n        e.report(next, true, .Lost, .None, mut out)\n        return false\n", "        e.counters.stale_slots += 1\n        return false\n"),
    ("endpoint: a slot that has grown too old is not a late send", "src/endpoint.blood",
     "        e.counters.stale_slots += 1\n        e.report(next, true, .Lost, .None, mut out)\n        return false\n", "        e.counters.stale_slots += 1\n        e.report(next, false, .Lost, .None, mut out)\n        return false\n"),
    ('endpoint: slots that have grown too old are not counted', 'src/endpoint.blood',
     '        e.counters.stale_slots += 1\n', ''),
    ('endpoint: a slot that has grown too old counts as a write of the turn', 'src/endpoint.blood',
     '        return false\n    }\n    // One write, so that',
     '        return true\n    }\n    // One write, so that'),

    # --- endpoint.blood: writing a request ---
    ('endpoint: the XID of a write that failed is used again', 'src/endpoint.blood',
     '            e.flights.skip_xid()\n',
     ''),
    ('endpoint: requests pile up in the buffer', 'src/endpoint.blood',
     '    e.request.clear()\n',
     ''),
    ('endpoint: the latency starts after the write', 'src/endpoint.blood',
     '    let written = try std.sys.Net.send_from(fd, e.request, 0)\n    let sent_late = nfspulse.prober.is_late_send(slot.due_ns, sent_ns)\n',
     '    let written = try std.sys.Net.send_from(fd, e.request, 0)\n    let sent_ns = std.sys.Clock.now()\n    let sent_late = nfspulse.prober.is_late_send(slot.due_ns, sent_ns)\n'),
    ('endpoint: part of a call is taken for the whole', 'src/endpoint.blood',
     '.Ok(count) => if count == e.request.len() { .None }',
     '.Ok(count) => if count > 0 { .None }'),
    ('endpoint: a full send buffer is reported as a failed write', 'src/endpoint.blood',
     '=> if cause.kind is .WouldBlock {',
     '=> if cause.kind is .BrokenPipe {'),
    ("endpoint: the probe of a failed write vanishes", "src/endpoint.blood",
     "            e.report(next, sent_late, .Lost, .Some(e.flights.next_xid()), mut out)\n", ""),
    ("endpoint: the probe of a failed write is never late", "src/endpoint.blood",
     "e.report(next, sent_late, .Lost, .Some(e.flights.next_xid()), mut out)", "e.report(next, false, .Lost, .Some(e.flights.next_xid()), mut out)"),
    ('endpoint: a failed write does not end the connection', 'src/endpoint.blood',
     '            e.lose_link(mut poller, move loss, mut out)\n            e.flights.skip_xid()\n',
     '            let _ = loss\n            e.flights.skip_xid()\n'),
    ('endpoint: the deadline ignores the timeout', 'src/endpoint.blood',
     'deadline_ns: sent_ns + e.timeout_ns,',
     'deadline_ns: sent_ns,'),
    ('endpoint: late sends are not noted on the call', 'src/endpoint.blood',
     '                deadline_ns: sent_ns + e.timeout_ns,\n                sent_late,\n',
     '                deadline_ns: sent_ns + e.timeout_ns,\n                sent_late: false,\n'),
    ('endpoint: the longest time behind is the last one', 'src/endpoint.blood',
     'if behind_ns > e.counters.behind_most_ns { e.counters.behind_most_ns = behind_ns }',
     'e.counters.behind_most_ns = behind_ns'),
    ('endpoint: the sum of the times behind is the last one', 'src/endpoint.blood',
     'e.counters.behind_total_ns = add_lateness(e.counters.behind_total_ns, behind_ns)',
     'e.counters.behind_total_ns = behind_ns'),
    ('endpoint: the sum of the times behind overflows', 'src/endpoint.blood',
     '    total_ns.saturating_add(behind_ns)\n', '    total_ns + behind_ns\n'),
    ('endpoint: how far behind a request was written is not counted', 'src/endpoint.blood',
     '            lateness.record(behind_ns)\n', ''),

    # --- endpoint.blood: the XID that each outcome carries ---
    ("endpoint: an answered probe carries no XID", "src/endpoint.blood",
     ".Probe { kind: flight.kind, sample, xid: .Some(reply.xid) }", ".Probe { kind: flight.kind, sample, xid: .None }"),
    ("endpoint: a probe that was given up carries no XID", "src/endpoint.blood",
     ".Probe { kind: flight.kind, sample: lost(flight), xid: .Some(xid) }", ".Probe { kind: flight.kind, sample: lost(flight), xid: .None }"),
    ("endpoint: a probe that was given up carries the XID of the call after it", "src/endpoint.blood",
     ".Probe { kind: flight.kind, sample: lost(flight), xid: .Some(xid) }", ".Probe { kind: flight.kind, sample: lost(flight), xid: .Some(e.flights.oldest_xid()) }"),
    ("endpoint: the probe of a failed write carries no XID", "src/endpoint.blood",
     "e.report(next, sent_late, .Lost, .Some(e.flights.next_xid()), mut out)", "e.report(next, sent_late, .Lost, .None, mut out)"),
    ("endpoint: the probe of a failed write carries the XID of the next call", "src/endpoint.blood",
     "e.report(next, sent_late, .Lost, .Some(e.flights.next_xid()), mut out)", "e.report(next, sent_late, .Lost, .Some(nfspulse.rpc.Xid { raw: e.flights.next_xid().raw.wrapping_add(1) }), mut out)"),
    ("endpoint: a probe that came due while a connection was opened carries an XID", "src/endpoint.blood",
     "            e.report(next, false, .Lost, .None, mut out)\n        } else if", "            e.report(next, false, .Lost, .Some(e.flights.next_xid()), mut out)\n        } else if"),
    ("endpoint: a probe without a connection carries an XID", "src/endpoint.blood",
     "        } else {\n            e.report(next, false, .Lost, .None, mut out)\n        }", "        } else {\n            e.report(next, false, .Lost, .Some(e.flights.next_xid()), mut out)\n        }"),

    # --- endpoint.blood: giving calls up ---
    ("endpoint: calls that are given up vanish", "src/endpoint.blood",
     ".GivenUp { flight } => out.push(Event { endpoint: e.index, what: .Probe { kind: flight.kind, sample: lost(flight), xid: .Some(xid) } }),", ".GivenUp { .. } => {},"),
    ('endpoint: calls in flight outlive their connection', 'src/endpoint.blood',
     '    e.flights.doom()\n', ''),
    ('endpoint: no limit on the calls given up in a turn', 'src/endpoint.blood',
     'if steps == SETTLES_PER_TURN {', 'if steps == SETTLES_PER_TURN * 1_000_000 {'),
    ('endpoint: one call fewer given up in a turn', 'src/endpoint.blood',
     'pub const SETTLES_PER_TURN: u64 = 256', 'pub const SETTLES_PER_TURN: u64 = 255'),
    ('endpoint: turns that leave calls to give up are not counted', 'src/endpoint.blood',
     'if due_ns <= now_ns { e.counters.settles_cut += 1 }', 'if due_ns <= now_ns { e.counters.settles_cut += 0 }'),
    ('endpoint: a turn that took slots says that it did nothing', 'src/endpoint.blood',
     '    taken > 0\n}', '    false\n}'),
    ('endpoint: a turn that gave calls up says that it did nothing', 'src/endpoint.blood',
     '    steps > 0\n}', '    false\n}'),
    ('endpoint: the wait ignores the next deadline', 'src/endpoint.blood',
     '        if due_ns < wake_ns { wake_ns = due_ns }\n',
     '        if due_ns < wake_ns { wake_ns = wake_ns }\n'),
    ("endpoint: the wait ignores the next slot", "src/endpoint.blood",
     "if e.next_slot() is .Some(next) { wake_ns = next.slot.due_ns }", "if e.next_slot() is .Some(next) { wake_ns = next.slot.due_ns + next.slot.due_ns / next.slot.due_ns }"),
    ('endpoint: the wait ignores the next attempt to connect', 'src/endpoint.blood',
     '        .Dial { at_ns } => if at_ns < wake_ns { wake_ns = at_ns },\n',
     '        .Dial { at_ns } => if at_ns < wake_ns { wake_ns = wake_ns },\n'),
    ('endpoint: the wait ignores the end of an attempt to connect', 'src/endpoint.blood',
     '        .GiveUp { at_ns } => if at_ns < wake_ns { wake_ns = at_ns },\n',
     '        .GiveUp { at_ns } => if at_ns < wake_ns { wake_ns = wake_ns },\n'),
    ("endpoint: finished while calls are in flight", "src/endpoint.blood",
     "e.begun && e.schedule.is_finished() && e.second.is_finished() && e.flights.open() == 0", "e.begun && e.schedule.is_finished() && e.second.is_finished()"),

    # --- endpoint.blood: reading ---
    ('endpoint: the latency ends before the read', 'src/endpoint.blood',
     '    let received = try e.assembler.receive(fd, READ_MAX)\n    // The latency of every reply completed by this read ends here, before any decoding.\n    let received_ns = std.sys.Clock.now()\n',
     '    let received_ns = std.sys.Clock.now()\n    let received = try e.assembler.receive(fd, READ_MAX)\n'),
    ('endpoint: replies are timed when they are decoded, not when they were read', 'src/endpoint.blood',
     'try e.handle_records(received_ns, mut out)',
     'try e.handle_records(received_ns + (std.sys.Clock.now() - received_ns), mut out)'),
    ('endpoint: the end of the stream is ignored', 'src/endpoint.blood',
     '            if count == 0 {\n                e.lose_link(mut poller, nfspulse.prober.LinkLoss.ServerClosed, mut out)\n                return .Something\n            }\n',
     ''),
    ('endpoint: a read that fails is ignored', 'src/endpoint.blood',
     '            if cause.kind is .WouldBlock || cause.is_interrupted() { return .Nothing }\n'
     '            e.lose_link(mut poller, nfspulse.prober.LinkLoss.Failed { cause }, mut out)\n'
     '            .Something\n',
     '            let _ = cause\n            .Nothing\n'),
    ('endpoint: a read that finds nothing after all ends the connection', 'src/endpoint.blood',
     'if cause.kind is .WouldBlock || cause.is_interrupted() { return .Nothing }',
     'if cause.is_interrupted() { return .Nothing }'),
    ('endpoint: an interrupted read ends the connection', 'src/endpoint.blood',
     'if cause.kind is .WouldBlock || cause.is_interrupted() { return .Nothing }',
     'if cause.kind is .WouldBlock { return .Nothing }'),
    ('endpoint: a socket that is reported twice is read twice', 'src/endpoint.blood',
     '    if e.read_ns.is_some() {\n        e.counters.repeated_events += 1\n        return .Nothing\n    }\n', ''),
    ('endpoint: repeated reports of a socket are not counted', 'src/endpoint.blood',
     '        e.counters.repeated_events += 1\n', ''),
    # Not planted: "a repeated report of a socket counts as something heard" (`.Something` for
    # `.Nothing` after the count above). It changes nothing: a report is a repeated one only
    # after a read of the same turn, which has said `.Something` already, and the reactor asks
    # only whether any report of the turn did. It survived the run of 2027-01-01.
    ('endpoint: reads that took all there was room for are not counted', 'src/endpoint.blood',
     'if count == READ_MAX { e.counters.reads_cut += 1 }', 'if count > READ_MAX { e.counters.reads_cut += 1 }'),
    ('endpoint: a read takes twice as much', 'src/endpoint.blood',
     'pub const READ_MAX: u64 = 16384', 'pub const READ_MAX: u64 = 32768'),
    ('endpoint: replies that no call was waiting for are not counted', 'src/endpoint.blood',
     '            e.counters.stray_replies += 1\n', ''),
    ('endpoint: what is left of a record goes to the next connection', 'src/endpoint.blood',
     '    e.swap_link(mut poller, .Up { fd: move fd })\n    e.assembler.reset()\n',
     '    e.swap_link(mut poller, .Up { fd: move fd })\n'),

    # --- endpoint.blood: the connection, its sockets and their tokens ---
    ('endpoint: an event for the connection before is taken for this one', 'src/endpoint.blood',
     '    if generation != e.generation { return .Stale }\n',
     ''),
    ('endpoint: the connection number stays when a socket is closed', 'src/endpoint.blood',
     '    e.generation = next_generation(e.generation)\n',
     ''),
    ('endpoint: the token leaves out the connection number', 'src/endpoint.blood',
     'std.sys.Token { raw: (index << 32) | kind | generation.to_u64() }',
     'std.sys.Token { raw: (index << 32) | kind | (generation.to_u64() & 0) }'),
    ('endpoint: the token leaves out what the socket is for', 'src/endpoint.blood',
     'std.sys.Token { raw: (index << 32) | kind | generation.to_u64() }',
     'std.sys.Token { raw: (index << 32) | generation.to_u64() }'),
    ('endpoint: the purposes that a token names are swapped', 'src/endpoint.blood',
     'if token.raw & 0x8000_0000 == 0 { .Rpc } else { .Handshake }',
     'if token.raw & 0x8000_0000 == 0 { .Handshake } else { .Rpc }'),
    ('endpoint: the generation of a token takes in the bit of its purpose', 'src/endpoint.blood',
     '(token.raw & 0x7fff_ffff).to_u32()', '(token.raw & 0xffff_ffff).to_u32()'),
    ('endpoint: after the last generation comes one that no token can hold', 'src/endpoint.blood',
     '    (generation + 1) & 0x7fff_ffff\n', '    generation + 1\n'),
    ('endpoint: the wait before the next attempt never grows', 'src/endpoint.blood',
     'e.retry_delay_ns = if delay_ns >= MAX_RETRY_DELAY_NS / 2 { MAX_RETRY_DELAY_NS } else { delay_ns * 2 }',
     'e.retry_delay_ns = delay_ns'),
    ('endpoint: the wait before the next attempt has no ceiling', 'src/endpoint.blood',
     'e.retry_delay_ns = if delay_ns >= MAX_RETRY_DELAY_NS / 2 { MAX_RETRY_DELAY_NS } else { delay_ns * 2 }',
     'e.retry_delay_ns = delay_ns * 2'),
    ('endpoint: a reply does not make the wait short again', 'src/endpoint.blood',
     '            e.retry_delay_ns = INITIAL_RETRY_DELAY_NS\n',
     ''),
    ('endpoint: the next attempt is made at once', 'src/endpoint.blood',
     'e.retry_ns = .Some(std.sys.Clock.now() + delay_ns)',
     'e.retry_ns = .Some(std.sys.Clock.now())'),
    ('endpoint: no attempt after the first', 'src/endpoint.blood',
     'e.retry_ns = .Some(std.sys.Clock.now() + delay_ns)',
     'e.retry_ns = .None'),
    ('endpoint: attempts are planned before the run has begun', 'src/endpoint.blood',
     'if e.address.is_none() || !e.begun {', 'if e.address.is_none() {'),
    ('endpoint: an attempt to connect is never given up', 'src/endpoint.blood',
     'let give_up_ns = std.sys.Clock.now() + e.timeout_ns',
     'let give_up_ns = std.u64.MAX - 1'),
    ('endpoint: an attempt to connect is given up at once', 'src/endpoint.blood',
     'let give_up_ns = std.sys.Clock.now() + e.timeout_ns',
     'let give_up_ns = std.sys.Clock.now()'),
    ('endpoint: a socket that cannot be watched becomes the connection all the same', 'src/endpoint.blood',
     '        .Err(why) => {\n            e.shut(mut poller, move fd)\n            e.lose_link(mut poller, move why, mut out)\n        },',
     '        .Err(why) => {\n            let _ = why\n            e.come_up(mut poller, move fd, mut out)\n        },'),
    ('endpoint: a socket that cannot be kept from blocking is used all the same', 'src/endpoint.blood',
     'std.sys.Net.set_nonblocking(fd, true) catch { cause => fail nfspulse.prober.LinkLoss.Failed { cause } }',
     'let _ = try std.sys.Net.set_nonblocking(fd, true)'),
    ("endpoint: an attempt that ended badly becomes the connection", "src/endpoint.blood",
     "                .Err(cause) => {\n                    e.shut(mut poller, move fd)\n                    e.attempt_failed(.Connection { why: .Connect { cause } }, mut out)\n                },\n", "                .Err(cause) => {\n                    let _ = cause\n                    e.come_up(mut poller, move fd, mut out)\n                },\n"),
    ("endpoint: an attempt whose socket cannot be watched goes on all the same", "src/endpoint.blood",
     "                .Err(cause) => {\n                    e.shut(mut poller, move fd)\n                    e.attempt_failed(.Connection { why: .Socket { cause } }, mut out)\n                },\n            }\n        },\n    }\n}\n", "                .Err(cause) => {\n                    let _ = cause\n                    e.swap_link(mut poller, .Connecting { fd: move fd, give_up_ns: std.sys.Clock.now() + e.timeout_ns })\n                },\n            }\n        },\n    }\n}\n"),
    ("endpoint: an attempt that ended well becomes the connection though its socket cannot be watched", "src/endpoint.blood",
     "                        .Err(cause) => {\n                            e.shut(mut poller, move fd)\n                            e.attempt_failed(.Connection { why: .Socket { cause } }, mut out)\n                        },\n", "                        .Err(cause) => {\n                            let _ = cause\n                            e.come_up(mut poller, move fd, mut out)\n                        },\n"),
    ('endpoint: lost connections are not counted', 'src/endpoint.blood',
     '    e.counters.lost_links += 1\n', ''),
    ('endpoint: failed attempts are not counted', 'src/endpoint.blood',
     '    e.counters.failed_attempts += 1\n', ''),
    ("endpoint: a retired endpoint keeps its socket", "src/endpoint.blood",
     "    e.swap_link(mut poller, .Down)\n    // Whatever was being fetched is of no use any more.\n", "    // Whatever was being fetched is of no use any more.\n"),
    # Not planted: "a closed socket stays with the poller" (`shut` without `deregister_fd`, and
    # the same in `Shaker.end`). Closing a descriptor takes it off the poller, on Linux and on
    # the simulated host, and the program is written not to depend on either.

    # --- endpoint.blood: TCP_USER_TIMEOUT on every RPC connection ---
    ("connection: a connection that is there at once is not told when to give up", "src/connection.blood",
     ".Connected { fd } => Started.Connected { fd: tuned(move fd, timeout_ns)?, source_port: .None },", ".Connected { fd } => Started.Connected { fd: move fd, source_port: .None },"),
    ("connection: a connection that cannot be told when to give up is used", "src/connection.blood",
     "        .Err(cause) => {\n            std.sys.Net.close_quiet(move fd)\n            fail Failure.Socket { cause }\n        },\n    }\n}\n\npriv fn start_reserved", "        .Err(_) => fd,\n    }\n}\n\npriv fn start_reserved"),
    ("connection: an attempt under way is not told when to give up", "src/connection.blood",
     ".InProgress { fd } => Started.InProgress { fd: tuned(move fd, timeout_ns)?, source_port: .None },", ".InProgress { fd } => Started.InProgress { fd: move fd, source_port: .None },"),
    ("connection: an attempt under way is told to give up after twice the timeout", "src/connection.blood",
     "nfspulse.sockopt.milliseconds_for(timeout_ns)", "nfspulse.sockopt.milliseconds_for(timeout_ns * 2)"),

    # --- reactor.blood: a turn ---
    ('reactor: every turn starts with the first endpoint', 'src/reactor.blood',
     'let first = r.stats.turns % count',
     'let first = r.stats.turns % count * 0'),
    ('reactor: the last endpoint is never worked', 'src/reactor.blood',
     '    for step in 0..count {\n        let at = (first + step) % count\n',
     '    for step in 0..count - 1 {\n        let at = (first + step) % count\n'),
    ('reactor: calls are not given up', 'src/reactor.blood',
     '            if r.endpoints[at].settle(mut out) { worked = true }\n',
     ''),
    ("reactor: attempts to connect are not tended", "src/reactor.blood",
     "            if r.endpoints[at].tend(mut r.poller, mut r.ports, mut out) { worked = true }\n", ""),
    ('reactor: overdue calls are given up before the due probes are sent', 'src/reactor.blood',
     '            if r.endpoints[at].send_due(mut r.poller, mut r.lateness, mut out) { worked = true }\n            if r.endpoints[at].settle(mut out) { worked = true }\n',
     '            if r.endpoints[at].settle(mut out) { worked = true }\n            if r.endpoints[at].send_due(mut r.poller, mut r.lateness, mut out) { worked = true }\n'),
    ('reactor: the wait is for the latest endpoint, not the earliest', 'src/reactor.blood',
     '                if at_ns < wake_ns { wake_ns = at_ns }\n            }\n        }\n        if r.shakers[at].step',
     '                if at_ns > wake_ns || wake_ns == std.u64.MAX { wake_ns = at_ns }\n            }\n        }\n        if r.shakers[at].step'),
    ('reactor: the wait ignores the handshakes', 'src/reactor.blood',
     '        if r.shakers[at].wake_ns() is .Some(at_ns) {\n            if at_ns < wake_ns { wake_ns = at_ns }\n        }\n',
     ''),
    ('reactor: the handshakes are not made', 'src/reactor.blood',
     '        if r.shakers[at].step(mut r.poller, mut out) { worked = true }\n',
     ''),
    ("reactor: a finished endpoint is not retired", "src/reactor.blood",
     "            if r.endpoints[at].is_finished() {\n                r.endpoints[at].retire(mut r.poller, mut r.ports)\n            } else if", "            if r.endpoints[at].is_finished() {\n            } else if"),
    ('reactor: a run is finished while handshakes have no outcome', 'src/reactor.blood',
     '        if r.shakers[index].has_begun() && !r.shakers[index].is_finished() { return false }\n',
     ''),
    # Not planted: "replies are decoded before the other sockets are read". The reactor reads
    # every ready socket before it decodes anything, so that no reply waits to be read, and so
    # to be timed, while another endpoint's replies are decoded. Decoding takes no time on the
    # simulated clock, so the two orders give the same samples there, and no test can tell
    # them apart. What the order is worth shows in scripts/measure-reactor.py, not here.
    # Not planted either: "what a handshake's socket reported is decoded as replies" (`digest`
    # for every purpose). `digest` does nothing for an endpoint that has not read in the turn.
    ('reactor: what was read is not decoded in the same turn', 'src/reactor.blood',
     'if at < count && nfspulse.endpoint.purpose_of(token) == .Rpc { r.endpoints[at].digest(mut r.poller, mut out) }',
     'if at + 1 < count && nfspulse.endpoint.purpose_of(token) == .Rpc { r.endpoints[at].digest(mut r.poller, mut out) }'),
    ('reactor: an event for no endpoint is not checked', 'src/reactor.blood',
     '        if at >= count {\n            r.stats.stale_events += 1\n',
     '        if at > count {\n            r.stats.stale_events += 1\n'),
    ('reactor: only the first event of a wait is handled', 'src/reactor.blood',
     '    for position in 0..reported {\n        let token = r.ready[position].token\n        if token == CALLERS_TOKEN {',
     '    for position in 0..1 {\n        let token = r.ready[position].token\n        if token == CALLERS_TOKEN {'),
    ('reactor: only what the first event of a wait read is decoded', 'src/reactor.blood',
     '    for position in 0..reported {\n        let token = r.ready[position].token\n        let at = nfspulse.endpoint.index_of(token)\n        if at < count &&',
     '    for position in 0..1 {\n        let token = r.ready[position].token\n        let at = nfspulse.endpoint.index_of(token)\n        if at < count &&'),
    ('reactor: connecting before the run does not wait for slow servers', 'src/reactor.blood',
     '        if !r.is_connecting() { break }\n        r.turn(mut out)?\n',
     '        if !r.is_connecting() { break }\n        break\n'),
    ("reactor: the wait ends a millisecond late", "src/reactor.blood", "if awaited { 0 } else { wake_ns.saturating_sub(std.sys.Clock.now()) }", "if awaited { 0 } else { wake_ns.saturating_sub(std.sys.Clock.now()) + 1_000_000 }"),

    # --- reactor.blood: what the loop counts about itself ---
    ('reactor: the events of the first half of a turn are not counted', 'src/reactor.blood',
     '    r.worked = worked\n    r.count_reported(out.len())\n', '    r.worked = worked\n'),
    ('reactor: the events of the second half of a turn are not counted', 'src/reactor.blood',
     '    r.count_reported(out.len())\n    // Reports that were for nobody', '    // Reports that were for nobody'),
    ('reactor: the events of a turn are counted from the start of the run', 'src/reactor.blood',
     '    r.reported_from = out.len()\n', ''),
    ('reactor: waits that ended with reports are not counted', 'src/reactor.blood',
     '    r.stats.waits_with_events += 1\n', ''),
    ('reactor: the most reports of a wait is the last number', 'src/reactor.blood',
     'if reported > r.stats.most_events { r.stats.most_events = reported }', 'r.stats.most_events = reported'),
    ('reactor: the most events of a turn is not kept', 'src/reactor.blood',
     'if reported > r.stats.most_reported { r.stats.most_reported = reported }', 'r.stats.most_reported = reported'),
    ('reactor: the 99th percentile of the times behind is the 99.9th', 'src/reactor.blood',
     'p99_ns: r.lateness.value_at(990),', 'p99_ns: r.lateness.value_at(999),'),
    ('reactor: the median of the times behind is the 99th percentile', 'src/reactor.blood',
     'p50_ns: r.lateness.value_at(500),', 'p50_ns: r.lateness.value_at(990),'),

    ('reactor: a descriptor of the caller that cannot be watched is passed over in silence', 'src/reactor.blood',
     '    std.sys.Poll.register_fd(mut r.poller, fd, CALLERS_TOKEN, std.sys.Interest.of(.Readable))?\n',
     '    let _ = try std.sys.Poll.register_fd(mut r.poller, fd, CALLERS_TOKEN, std.sys.Interest.of(.Readable))\n'),

    # --- reactor.blood: whose socket an event is for ---
    ("reactor: a report for a handshake's socket goes to the RPC connection, and the other way round", 'src/reactor.blood',
     '            .Rpc => match r.endpoints[at].ready(', '            .Handshake => match r.endpoints[at].ready('),
    ('reactor: events for no endpoint are not counted', 'src/reactor.blood',
     '        if at >= count {\n            r.stats.stale_events += 1\n            continue\n',
     '        if at >= count {\n            continue\n'),
    ('reactor: events for a closed RPC connection are not counted', 'src/reactor.blood',
     '                .Stale => r.stats.stale_events += 1,\n                .Nothing => {},',
     '                .Stale => {},\n                .Nothing => {},'),
    ("reactor: events for a closed handshake's socket are not counted", 'src/reactor.blood',
     '                .Stale => r.stats.stale_events += 1,\n                .Ended => heard = true,',
     '                .Stale => {},\n                .Ended => heard = true,'),
    ("reactor: the caller's descriptor is taken for an endpoint's socket", 'src/reactor.blood',
     '        if token == CALLERS_TOKEN {\n', '        if false {\n'),
    ("reactor: the caller is not told that its descriptor is ready", 'src/reactor.blood',
     '            r.nudged = true\n', ''),
    ("reactor: the caller is told again and again that its descriptor was ready", 'src/reactor.blood',
     '    r.nudged = false\n    nudged\n', '    nudged\n'),

    # --- reactor.blood: a loop that fails ---
    ('reactor: a wait that fails is taken for one that reported nothing', 'src/reactor.blood',
     'catch { cause => fail Failure.CannotWait { cause } }', 'catch { _ => 0 }'),
    ('reactor: a wait that fails is told as a missing poller', 'src/reactor.blood',
     'catch { cause => fail Failure.CannotWait { cause } }', 'catch { cause => fail Failure.NoPoller { cause } }'),
    ('reactor: a missing poller is told as a wait that failed', 'src/reactor.blood',
     'catch { cause => fail Failure.NoPoller { cause } }', 'catch { cause => fail Failure.CannotWait { cause } }'),
    ('reactor: work ahead and no moment to wait for is not noticed', 'src/reactor.blood',
     '        if r.has_something_ahead() { fail Failure.NothingToWaitFor }\n', ''),
    ("reactor: an attempt to connect that is under way is nothing ahead", "src/reactor.blood",
     "        if r.endpoints[index].is_opening() { return true }\n        if r.endpoints[index].has_begun()", "        if r.endpoints[index].has_begun()"),
    ('reactor: slots and calls in flight are nothing ahead', 'src/reactor.blood',
     '        if r.endpoints[index].has_begun() && !r.endpoints[index].is_finished() { return true }\n', ''),
    ('reactor: handshakes are nothing ahead', 'src/reactor.blood',
     '        if r.shakers[index].has_begun() && !r.shakers[index].is_finished() { return true }\n', ''),
    ('reactor: the loop is stopped one idle turn later', 'src/reactor.blood',
     'if r.idle_turns >= MOST_IDLE_TURNS {', 'if r.idle_turns > MOST_IDLE_TURNS {'),
    ('reactor: a turn that did something does not clear the idle turns', 'src/reactor.blood',
     '        r.idle_turns = 0\n        return\n', '        return\n'),
    ('reactor: the most idle turns in a row is not kept', 'src/reactor.blood',
     '    if r.idle_turns > r.stats.most_idle_turns { r.stats.most_idle_turns = r.idle_turns }\n', ''),
    ('reactor: a wait that a signal cut short is an idle turn', 'src/reactor.blood',
     'r.count_turn(worked || (remaining_ns > 0 && (interrupted || in_time)))?',
     'r.count_turn(worked || (remaining_ns > 0 && in_time))?'),
    ('reactor: a wait that lasted until its moment is an idle turn', 'src/reactor.blood',
     'r.count_turn(worked || (remaining_ns > 0 && (interrupted || in_time)))?',
     'r.count_turn(worked || (remaining_ns > 0 && interrupted))?'),
    ('reactor: a wait with no time to wait is no idle turn', 'src/reactor.blood',
     'r.count_turn(worked || (remaining_ns > 0 && (interrupted || in_time)))?',
     'r.count_turn(worked || interrupted || in_time)?'),
    ('reactor: a wait that ends at its moment exactly came back early', 'src/reactor.blood',
     'let in_time = std.sys.Clock.now() >= wake_ns', 'let in_time = std.sys.Clock.now() > wake_ns'),
    ('reactor: waits that a signal cut short are not counted', 'src/reactor.blood',
     'if interrupted { r.stats.waits_interrupted += 1 } else if', 'if interrupted { r.stats.waits_interrupted += 0 } else if'),
    ('reactor: waits that came back early are not counted', 'src/reactor.blood',
     'else if !in_time && !awaited { r.stats.waits_early += 1 }', 'else if !in_time && !awaited { r.stats.waits_early += 0 }'),
    ("reactor: a wait that was not to sleep counts as one that came back early", "src/reactor.blood",
     'else if !in_time && !awaited {', 'else if !in_time {'),
    ('reactor: what was heard is no progress', 'src/reactor.blood',
     'r.count_turn(worked || heard || (remaining_ns > 0 && woke_ns >= wake_ns))?',
     'r.count_turn(worked || (remaining_ns > 0 && woke_ns >= wake_ns))?'),
    ('reactor: a wait that lasted until its moment and then heard from nobody is an idle turn', 'src/reactor.blood',
     'r.count_turn(worked || heard || (remaining_ns > 0 && woke_ns >= wake_ns))?',
     'r.count_turn(worked || heard)?'),
    ('reactor: reports for nobody after no wait at all are progress', 'src/reactor.blood',
     'r.count_turn(worked || heard || (remaining_ns > 0 && woke_ns >= wake_ns))?',
     'r.count_turn(worked || heard || woke_ns >= wake_ns)?'),
    ('reactor: the sentence for a missing poller leaves out the reason', 'src/reactor.blood',
     'the system gave no poller (epoll): ${cause.kind.message()}"', 'the system gave no poller (epoll)"'),
    ('reactor: the sentence for a wait that failed leaves out the reason', 'src/reactor.blood',
     "the servers' answers: ${cause.kind.message()}. Nothing is known", "the servers' answers. Nothing is known"),
    ('reactor: the sentence for no moment to wait for does not ask for a report', 'src/reactor.blood',
     'and no moment to wait for. This is a defect in nfspulse; please report it with the command line that was used",',
     'and no moment to wait for",'),
    ('reactor: the sentence for a loop that spins leaves out the number of turns', 'src/reactor.blood',
     'the probing loop made $turns turns in a row', 'the probing loop made many turns in a row'),

    # --- handshake.blood ---
    ('handshake: a last part of a second gets no handshake', 'src/handshake.blood',
     'run_ns / INTERVAL_NS + (if run_ns % INTERVAL_NS == 0 { 0 } else { 1 })', 'run_ns / INTERVAL_NS'),
    ('handshake: a run of whole seconds gets a handshake at its very end', 'src/handshake.blood',
     'run_ns / INTERVAL_NS + (if run_ns % INTERVAL_NS == 0 { 0 } else { 1 })', 'run_ns / INTERVAL_NS + 1'),
    ('handshake: the number of handshakes counts more than 2^32 - 1 probes', 'src/handshake.blood',
     'let probes = std.num.min(count, 0xffff_ffff)', 'let probes = count'),
    ('handshake: a handshake every two seconds', 'src/handshake.blood',
     'pub const INTERVAL_NS: u64 = 1_000_000_000', 'pub const INTERVAL_NS: u64 = 2_000_000_000'),
    ('handshake: a handshake may take the whole timeout', 'src/handshake.blood',
     '    std.num.min(timeout_ns, MAX_TIMEOUT_NS)\n', '    timeout_ns\n'),
    ('handshake: a handshake may take 900 ms whatever the timeout', 'src/handshake.blood',
     '    std.num.min(timeout_ns, MAX_TIMEOUT_NS)\n', '    MAX_TIMEOUT_NS\n'),
    ('handshake: a handshake may take a whole second', 'src/handshake.blood',
     'pub const MAX_TIMEOUT_NS: u64 = 900_000_000', 'pub const MAX_TIMEOUT_NS: u64 = 1_000_000_000'),
    ('handshake: the time allowed counts from the slot, not from the start of the attempt', 'src/handshake.blood',
     'give_up_ns: started_ns + allowed_ns',
     'give_up_ns: slot.due_ns + allowed_ns'),
    ('handshake: an attempt is given up a nanosecond late', 'src/handshake.blood',
     '        if std.sys.Clock.now() < give_up_ns { return false }\n', '        if std.sys.Clock.now() <= give_up_ns { return false }\n'),
    ('handshake: an attempt under way is given up at the next turn', 'src/handshake.blood',
     '        if std.sys.Clock.now() < give_up_ns { return false }\n', ''),
    ('handshake: an answer at the very end of the time allowed is lost', 'src/handshake.blood',
     'if took_ns > allowed_ns { .Lost } else { outcome }',
     'if took_ns >= allowed_ns { .Lost } else { outcome }'),
    ('handshake: an answer after the time allowed counts', 'src/handshake.blood',
     'in_time(ended, took_ns, give_up_ns - started_ns)',
     'ended'),
    ('handshake: a handshake ends when it is looked at, not when the wait returned', 'src/handshake.blood',
     'let took_ns = woke_ns.saturating_sub(started_ns)',
     'let took_ns = std.sys.Clock.now().saturating_sub(started_ns)'),
    ('handshake: the latency counts from the slot', 'src/handshake.blood',
     'Attempt.Pending { fd: move fd, slot, started_ns, give_up_ns',
     'Attempt.Pending { fd: move fd, slot, started_ns: slot.due_ns, give_up_ns'),
    ('handshake: the latency of a handshake that is answered at once counts from the slot', 'src/handshake.blood',
     '            .Connected { fd } => {\n                let took_ns = std.sys.Clock.now() - started_ns\n',
     '            .Connected { fd } => {\n                let took_ns = std.sys.Clock.now() - slot.due_ns\n'),
    ('handshake: an answer at once after the time allowed counts', 'src/handshake.blood',
     'in_time(.Answered { latency_ns: took_ns }, took_ns, allowed_ns)',
     '.Answered { latency_ns: took_ns }'),
    ('handshake: a refusal at once after the time allowed is a refusal', 'src/handshake.blood',
     'in_time(outcome_of_failure(cause), took_ns, allowed_ns)',
     'outcome_of_failure(cause)'),
    ('handshake: attempts that end at once follow one another in one turn', 'src/handshake.blood',
     '        if s.start(slot, mut poller, mut out) { break }\n',
     '        if s.start(slot, mut poller, mut out) && s.is_pending() { break }\n'),
    ('handshake: a slot for which no attempt was made ends the turn', 'src/handshake.blood',
     '        if s.start(slot, mut poller, mut out) { break }\n',
     '        let _ = s.start(slot, mut poller, mut out)\n        break\n'),
    ('handshake: the turn after an attempt works with the clock reading of this one', 'src/handshake.blood',
     '        if s.start(slot, mut poller, mut out) { break }\n',
     '        if s.start(slot, mut poller, mut out) {\n            s.batch_ns = .Some(now_ns)\n            break\n        }\n'),
    ('handshake: a refusal is a loss', 'src/handshake.blood',
     'if code == std.os.ECONNREFUSED { .Refused } else { .Lost }', 'if code == std.os.ECONNREFUSED { .Lost } else { .Lost }'),
    ('handshake: a failure with any code is a refusal', 'src/handshake.blood',
     'if code == std.os.ECONNREFUSED { .Refused } else { .Lost }', 'if code == std.os.ECONNREFUSED { .Refused } else { .Refused }'),
    ('handshake: a failure of any kind is a refusal', 'src/handshake.blood',
     '        _ => .Lost,\n', '        _ => .Refused,\n'),
    ('handshake: the number of the socket stays when it is closed', 'src/handshake.blood',
     '            s.generation = nfspulse.endpoint.next_generation(s.generation)\n', ''),
    ("handshake: a report for an earlier handshake's socket ends this one", 'src/handshake.blood',
     '    if generation != s.generation { return .Stale }\n', ''),
    ('handshake: an attempt that has ended has no outcome', 'src/handshake.blood',
     '            out.push(event(s.index, slot, sent_late, outcome))\n', ''),
    ('handshake: the socket is watched for bytes, not for the end of the attempt', 'src/handshake.blood',
     'token, std.sys.Interest.of(.Writable))', 'token, std.sys.Interest.of(.Readable))'),
    ('handshake: no limit on the slots of a turn', 'src/handshake.blood',
     'if taken == SLOTS_PER_TURN {', 'if taken == SLOTS_PER_TURN * 1_000_000 {'),
    ('handshake: one slot more to a turn', 'src/handshake.blood',
     'pub const SLOTS_PER_TURN: u64 = 64', 'pub const SLOTS_PER_TURN: u64 = 65'),
    ('handshake: turns that leave slots are not counted', 'src/handshake.blood',
     '                    s.counters.slots_cut += 1\n', ''),
    ('handshake: a handshake far behind its slot is not a late send', 'src/handshake.blood',
     '            out.push(event(s.index, slot, true, .Lost))\n            continue\n',
     '            out.push(event(s.index, slot, false, .Lost))\n            continue\n'),
    ('handshake: a handshake is made however far behind its slot', 'src/handshake.blood',
     '        if nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, s.timeout_ns) {',
     '        if false {'),
    ("handshake: a handshake whose slot has grown too old by its turn is made", 'src/handshake.blood',
     '    if nfspulse.prober.is_too_late_to_send(slot.due_ns, started_ns, s.timeout_ns) {',
     '    if false {'),
    ('handshake: a handshake is too far behind after the time allowed, not after the timeout', 'src/handshake.blood',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, s.timeout_ns)',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, time_allowed(s.timeout_ns))'),
    ('handshake: a handshake that starts late is not a late send', 'src/handshake.blood',
     'let sent_late = nfspulse.prober.is_late_send(slot.due_ns, started_ns)', 'let sent_late = false'),
    ('handshake: the slots after an attempt do not wait for it', 'src/handshake.blood',
     'if s.start(slot, mut poller, mut out) { break }', 'let _ = s.start(slot, mut poller, mut out)'),
    ('handshake: attempts that were started are not counted', 'src/handshake.blood',
     '    s.counters.started += 1\n', ''),
    ('handshake: the longest time behind is the last one', 'src/handshake.blood',
     'if behind_ns > s.counters.behind_most_ns { s.counters.behind_most_ns = behind_ns }',
     's.counters.behind_most_ns = behind_ns'),
    ('handshake: the sum of the times behind is the last one', 'src/handshake.blood',
     's.counters.behind_total_ns = nfspulse.endpoint.add_lateness(s.counters.behind_total_ns, behind_ns)',
     's.counters.behind_total_ns = behind_ns'),
    ('handshake: a socket that cannot be watched is not counted', 'src/handshake.blood',
     '                        std.sys.Net.close_quiet(move fd)\n                        s.counters.without_socket += 1\n',
     '                        std.sys.Net.close_quiet(move fd)\n'),
    ('handshake: the wait ignores the end of the time allowed', 'src/handshake.blood',
     '        .Pending { give_up_ns, .. } => .Some(give_up_ns),\n', '        .Pending { .. } => .None,\n'),
    ('handshake: the wait ignores the next handshake', 'src/handshake.blood',
     '                .Some(slot) => .Some(slot.due_ns),\n', '                .Some(_) => .None,\n'),
    ('handshake: finished while an attempt is under way', 'src/handshake.blood',
     's.begun && s.schedule.is_finished() && !s.is_pending()', 's.begun && s.schedule.is_finished()'),

    # --- capacity.blood ---
    ("capacity: the limit is one timeout's calls", 'src/capacity.blood',
     '2 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     'timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN'),
    ("capacity: the limit is that of phase A1, three timeouts' calls", 'src/capacity.blood',
     '2 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '3 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN'),
    ('capacity: the limit forgets the writes of a turn', 'src/capacity.blood',
     '2 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '2 * timetables * (timeout_ns / interval_ns + 1)'),
    ('capacity: the limit forgets the second timetable', 'src/capacity.blood',
     '2 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '2 * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN'),
    ('capacity: the limit forgets the call at the end of the timeout', 'src/capacity.blood',
     '2 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '2 * timetables * (timeout_ns / interval_ns) + nfspulse.endpoint.SENDS_PER_TURN'),
    ('capacity: the calls in step forget the call at the end of the timeout', 'src/capacity.blood',
     '{\n    timetables * (timeout_ns / interval_ns + 1)\n}',
     '{\n    timetables * (timeout_ns / interval_ns)\n}'),
    ('capacity: the need is of one endpoint', 'src/capacity.blood',
     'bytes: endpoints.saturating_mul(bytes_each) }',
     'bytes: bytes_each }'),
    ('capacity: the need of many endpoints overflows', 'src/capacity.blood',
     'bytes: endpoints.saturating_mul(bytes_each) }',
     'bytes: endpoints * bytes_each }'),
    ('capacity: the need counts seats, not chunks and their table', 'src/capacity.blood',
     'nfspulse.flights.peak_bytes_for(calls)',
     'calls * nfspulse.flights.seat_bytes()'),
    ('capacity: the need leaves out the table that is being replaced', 'src/capacity.blood',
     'nfspulse.flights.peak_bytes_for(calls)',
     'nfspulse.flights.retained_bytes_for(calls)'),
    ('capacity: the need is that of a client that is never held up', 'src/capacity.blood',
     'let calls = most_calls(interval_ns, timeout_ns, timetables)',
     'let calls = calls_in_step(interval_ns, timeout_ns, timetables)'),
    ('capacity: the budget is passed at its own figure', 'src/capacity.blood',
     'n.bytes <= LEDGER_BUDGET_BYTES',
     'n.bytes < LEDGER_BUDGET_BYTES'),
    ('capacity: one endpoint too many fits', 'src/capacity.blood',
     'LEDGER_BUDGET_BYTES / n.bytes_each',
     'LEDGER_BUDGET_BYTES / n.bytes_each + 1'),

    # --- histogram.blood ---
    ('histogram: a value is told apart by one bit fewer', 'src/histogram.blood',
     '(octave + 1) * PIECE + (value >> octave) - PIECE', '(octave + 1) * PIECE + (value >> (octave + 1)) - PIECE'),
    ('histogram: the lowest value of a bucket leaves out the top bit', 'src/histogram.blood',
     '(index % PIECE + PIECE) << octave', '(index % PIECE) << octave'),
    ('histogram: the highest value of a bucket is the lowest of the next', 'src/histogram.blood',
     'lowest_equal(value) + (1 << octave_of(value)) - 1', 'lowest_equal(value) + (1 << octave_of(value))'),
    ('histogram: one piece too few', 'src/histogram.blood',
     '    buckets + 1\n}', '    buckets\n}'),
    ('histogram: the first value beyond the buckets is not taken for the highest', 'src/histogram.blood',
     'if own < h.pieces.len() * PIECE { own }', 'if own <= h.pieces.len() * PIECE { own }'),
    ('histogram: a value beyond the buckets is counted as zero', 'src/histogram.blood',
     'else { index_of(h.highest) }', 'else { 0 }'),
    ('histogram: a piece is made anew for every value', 'src/histogram.blood',
     '    if h.pieces[piece].len() == 0 {\n', '    if true {\n'),
    ('histogram: the values of a piece are not counted', 'src/histogram.blood',
     '    h.in_piece[piece] += 1\n', ''),
    ('histogram: the values are not counted', 'src/histogram.blood',
     '    h.total += 1\n', ''),
    ('histogram: the pieces that are allocated are not counted', 'src/histogram.blood',
     '        h.allocated += 1\n', ''),
    ('histogram: the most bytes leave out the tables', 'src/histogram.blood',
     'pieces * (PIECE * 8 + std.mem.size_of<Vec<u64>>() + 8)', 'pieces * (PIECE * 8)'),
    ('histogram: the rank of a percentile rounds down', 'src/histogram.blood',
     'std.f64.ceil(quantile * h.total.to_f64())', 'std.f64.floor(quantile * h.total.to_f64())'),
    ('histogram: the quantile is worked out in one division', 'src/histogram.blood',
     'let quantile = per_mille.to_f64() / 10.0 / 100.0', 'let quantile = per_mille.to_f64() / 1000.0'),
    ('histogram: the lowest percentile asks for no value at all', 'src/histogram.blood',
     'std.num.max(std.f64.ceil(quantile * h.total.to_f64()).to_u64(), 1)',
     'std.num.max(std.f64.ceil(quantile * h.total.to_f64()).to_u64(), 0)'),
    ('histogram: a piece whose values just reach the rank is passed over', 'src/histogram.blood',
     'if before + h.in_piece[piece] < wanted {', 'if before + h.in_piece[piece] <= wanted {'),
    ('histogram: a percentile is one value further up', 'src/histogram.blood',
     '            if before >= wanted {', '            if before > wanted {'),
    ('histogram: a percentile is the lower edge of its bucket', 'src/histogram.blood',
     'return if per_mille == 0 { lowest_equal(value) } else { highest_equal(value) }',
     'return lowest_equal(value)'),
    ('histogram: the lowest percentile is the upper edge of its bucket', 'src/histogram.blood',
     'return if per_mille == 0 { lowest_equal(value) } else { highest_equal(value) }',
     'return highest_equal(value)'),

    # --- summary.blood ---
    # The raw latencies of phase A1 are a histogram now: "latencies not sorted", the two defects
    # of the percentile's rank and the two of the hand-made formatting are replaced by the
    # defects of histogram.blood above and of `milliseconds` below.
    ('summary: a late send counted only when the probe was answered', 'src/summary.blood',
     RPC_COUNTED,
     "    t.probes += 1\n"
     "    match sample.outcome {\n"
     "        .Answered { latency_ns } => {\n"
     "            if sample.sent_late { t.late_sends += 1 }\n"
     "            t.record_latency(latency_ns)\n"
     "        },\n"
     "        .Lost => t.lost += 1,\n"
     "        .ErrorReply { .. } => t.error_replies += 1,\n"),
    ('summary: probes counted only when answered', 'src/summary.blood',
     RPC_COUNTED,
     RPC_COUNTED.replace("    t.probes += 1\n", "    if sample.outcome is .Answered { .. } { t.probes += 1 }\n")),
    ('summary: an error reply counted as lost', 'src/summary.blood',
     '        .ErrorReply { .. } => t.error_replies += 1,',
     '        .ErrorReply { .. } => t.lost += 1,'),
    ('summary: a lost probe counted as an error reply', 'src/summary.blood',
     '        .Lost => t.lost += 1,\n        .ErrorReply { .. }',
     '        .Lost => t.error_replies += 1,\n        .ErrorReply { .. }'),
    ('summary: a late handshake is not counted as late', 'src/summary.blood',
     HANDSHAKE_COUNTED,
     HANDSHAKE_COUNTED.replace("    if sample.sent_late { t.late_sends += 1 }\n", "")),
    ('summary: a refused handshake counted as lost', 'src/summary.blood',
     '        .Refused => t.error_replies += 1,',
     '        .Refused => t.lost += 1,'),
    ('summary: a lost handshake counted as refused', 'src/summary.blood',
     '        .Lost => t.lost += 1,\n        .Refused',
     '        .Lost => t.error_replies += 1,\n        .Refused'),
    ('summary: the fastest probe is the first one', 'src/summary.blood',
     '.Some(fastest) => .Some(std.num.min(fastest, latency_ns)),', '.Some(fastest) => .Some(fastest),'),
    ('summary: the slowest probe is the last one', 'src/summary.blood',
     '.Some(slowest) => .Some(std.num.max(slowest, latency_ns)),', '.Some(_) => .Some(latency_ns),'),
    ('summary: a percentile may lie above the slowest probe', 'src/summary.blood',
     '.Some(std.num.min(t.latencies.value_at(per_mille), slowest))',
     '.Some(t.latencies.value_at(per_mille))'),
    ('summary: the median is the 90th percentile', 'src/summary.blood',
     '    t.percentile(500)\n', '    t.percentile(900)\n'),
    ("layers: the network layer may lie above NULL's median", "src/layers.blood",
     "let network_top = at_most(handshake_ns, if rpc_top.is_some() { rpc_top } else { getattr_ns })", "let network_top = handshake_ns"),
    ("layers: without NULL there is no network layer", "src/layers.blood",
     "        .None => .Some(ns),\n", "        .None => .None,\n"),
    ("layers: the rpc layer is NULL's whole median", "src/layers.blood",
     "rpc: thickness(b.network_top, b.rpc_top)", "rpc: b.rpc_top"),
    ("layers: the rpc layer without NULL is zero", "src/layers.blood",
     "    let .Some(high) = top else { return .None }\n", "    let .Some(high) = top else { return .Some(0) }\n"),
    ("layers: without a handshake the rpc layer is NULL's median", "src/layers.blood",
     "    let .Some(low) = bottom else { return .None }\n", "    let .Some(low) = bottom else { return top }\n"),
    ('summary: a latency has two decimals', 'src/summary.blood',
     'std.text.fmt_f64_fixed_ties_even(seconds * 1000.0, 3)', 'std.text.fmt_f64_fixed_ties_even(seconds * 1000.0, 2)'),
    ('summary: the whole seconds of a latency are left out', 'src/summary.blood',
     '(ns / 1_000_000_000).to_f64() + (ns % 1_000_000_000).to_f64() / 1_000_000_000.0',
     '(ns % 1_000_000_000).to_f64() / 1_000_000_000.0'),
    ('summary: a latency that does not exist is printed as zero', 'src/summary.blood',
     'let .Some(ns) = latency_ns else { return NOT_AVAILABLE }', 'let ns = latency_ns ?? 0'),
    ('summary: the counts have a column one cell wider', 'src/summary.blood',
     'priv const COUNT_WIDTH: u64 = 8', 'priv const COUNT_WIDTH: u64 = 9'),
    ('summary: the latencies have a column one cell narrower', 'src/summary.blood',
     'priv const LATENCY_WIDTH: u64 = 10', 'priv const LATENCY_WIDTH: u64 = 9'),
    ('summary: the 99.9th percentile is shown from a thousand answers', 'src/summary.blood',
     'pub const MIN_ANSWERS_FOR_P999: u64 = 10000', 'pub const MIN_ANSWERS_FOR_P999: u64 = 1000'),
    ('summary: the 99.9th percentile is not shown for exactly ten thousand answers', 'src/summary.blood',
     'if t.answered() < MIN_ANSWERS_FOR_P999 { .None }', 'if t.answered() <= MIN_ANSWERS_FOR_P999 { .None }'),
    ('summary: the columns of lost probes and error replies are swapped', 'src/summary.blood',
     '[t.probes, t.lost, t.error_replies, t.late_sends]', '[t.probes, t.error_replies, t.lost, t.late_sends]'),
    ('summary: the p99 column shows the 99.9th percentile', 'src/summary.blood',
     't.percentile(900), t.percentile(990), p999', 't.percentile(900), t.percentile(999), p999'),
    ('summary: the p90 and p99 columns are swapped', 'src/summary.blood',
     't.percentile(900), t.percentile(990), p999', 't.percentile(990), t.percentile(900), p999'),
    ("summary: the row of the handshakes shows the NULL probes' figures", 'src/summary.blood',
     'row("handshake", part.handshake)', 'row("handshake", part.null)'),
    ("summary: the layers take the handshake for NULL and NULL for the handshake", "src/summary.blood",
     "nfspulse.layers.layers_of(part.handshake.median(), part.null.median(), .None)", "nfspulse.layers.layers_of(part.null.median(), part.handshake.median(), .None)"),
    ('summary: the two layers are printed under each other\'s name', 'src/summary.blood',
     'network ${milliseconds(layers.network)}   rpc ${milliseconds(layers.rpc)}',
     'network ${milliseconds(layers.rpc)}   rpc ${milliseconds(layers.network)}'),
    ('summary: the tables have no name', 'src/summary.blood',
     '        text.push_line(part.label)\n', ''),

    # --- outbox.blood ---
    ('outbox: a queue of 255 texts', 'src/outbox.blood',
     'pub const QUEUE_LENGTH: u64 = 256', 'pub const QUEUE_LENGTH: u64 = 255'),
    ('outbox: the end of a run waits fifty seconds for a reader', 'src/outbox.blood',
     'pub const GRACE_NS: u64 = 5_000_000_000', 'pub const GRACE_NS: u64 = 50_000_000_000'),
    ('outbox: results that find no room are dropped in silence', 'src/outbox.blood',
     '    o.offer(text)\n}', '    let _ = o.offer(text)\n    true\n}'),
    ('outbox: a note that is left out is not counted', 'src/outbox.blood',
     '    if !o.offer("$line\\n") {\n        o.owed += 1\n        o.left_out += 1\n',
     '    if !o.offer("$line\\n") {\n        o.owed += 1\n'),
    ('outbox: the reader is not told of a note that was left out', 'src/outbox.blood',
     '    if !o.offer("$line\\n") {\n        o.owed += 1\n        o.left_out += 1\n',
     '    if !o.offer("$line\\n") {\n        o.left_out += 1\n'),
    ('outbox: the line about a gap says how many notes the whole run left out', 'src/outbox.blood',
     '        if !o.offer("nfspulse: ${left_out_sentence(o.owed)}\\n") {',
     '        if !o.offer("nfspulse: ${left_out_sentence(o.left_out)}\\n") {'),
    ('outbox: the line about a gap is shown again with every note', 'src/outbox.blood',
     '        o.owed = 0\n    }\n    if !o.offer(', '    }\n    if !o.offer('),
    ('outbox: a gap whose line finds no room is forgotten', 'src/outbox.blood',
     '            o.owed += 1\n            o.left_out += 1\n            return\n',
     '            o.owed += 1\n            o.left_out += 1\n'),
    ('outbox: the line about a gap that finds no room is not counted as left out', 'src/outbox.blood',
     '            o.owed += 1\n            o.left_out += 1\n            return\n',
     '            return\n'),
    ('outbox: one note that was left out is told in the plural', 'src/outbox.blood',
     'let notes = if count == 1 { "1 note was" } else { "$count notes were" }',
     'let notes = "$count notes were"'),
    ('outbox: the end of a stream does not tell of the notes still left out', 'src/outbox.blood',
     '        let _ = o.put("nfspulse: ${left_out_sentence(o.owed)}\\n")\n', ''),
    ("outbox: a note takes the place that is kept for the last line", "src/outbox.blood", "if length >= o.room.texts { return false }", "if length > o.room.texts { return false }"),
    # Not planted: "the queue of a stream with a writer has no place for the last line"
    # (`QUEUE_LENGTH + 1` as `QUEUE_LENGTH` in `Outbox.open`). It survived the run of
    # 2027-01-01, and no test can tell: the last line needs its place only while the writer is
    # stuck with the queue full, and the writer of a test is never stuck (see the note in
    # src/outbox_tests.blood). The defect below plants the same in a held stream, where a test
    # plays the writer. The stream with a writer is for scripts/output-and-signals.py.
    ("outbox: the queue of a held stream has no place for the last line", "src/outbox.blood", ".Held { lines: std.sync.Channel.new<str>(room.texts + 1) }", ".Held { lines: std.sync.Channel.new<str>(room.texts) }"),
    ('outbox: the queue of a stream with a writer is never closed', 'src/outbox.blood',
     '        .Queued { lines, .. } => lines.close(),\n', '        .Queued { .. } => {},\n'),
    ("outbox: the writer forgets that a write failed", "src/outbox.blood", "                written.failure = .Some(cause)\n                if stream == .Out { break }\n", "                let _ = cause\n"),
    ('outbox: a failure to write in the calling thread is reported as delivered', 'src/outbox.blood',
     '                .Some(cause) => End.Failed { cause, after: 0 },\n', '                .Some(_) => End.Delivered,\n'),
    ('outbox: the report of a stream with a writer leaves out the notes that were left out', 'src/outbox.blood',
     '            Report { end, notes_left_out: left_out }\n        },\n    }\n}',
     '            Report { end, notes_left_out: 0 }\n        },\n    }\n}'),
    ('outbox: the report of a held stream leaves out the notes that were left out', 'src/outbox.blood',
     'Report { end: .Delivered, notes_left_out: left_out }', 'Report { end: .Delivered, notes_left_out: 0 }'),
    ('outbox: the stream that cannot be started is named as the other one', 'src/outbox.blood',
     '        .Out => "standard output",\n', '        .Out => "standard error",\n'),
    ('outbox: a writer that is left behind ends the program with success', 'src/outbox.blood',
     'pub fn Outbox.abandon(move o: Outbox, status: u8) needs { std.sys.Process } {\n    std.sys.Process.exit(status)\n',
     'pub fn Outbox.abandon(move o: Outbox, status: u8) needs { std.sys.Process } {\n    std.sys.Process.exit(0)\n'),
    ('outbox: two writers that are left behind end the program with success', 'src/outbox.blood',
     '    std.sys.Process.exit(status)\n    let _ = other.finish()\n',
     '    std.sys.Process.exit(0)\n    let _ = other.finish()\n'),

    # --- sockopt.blood ---
    ("sockopt: a timeout under a millisecond asks for the system's default", 'src/sockopt.blood',
     'if ms == 0 { 1 } else if', 'if ms == 0 { 0 } else if'),
    ('sockopt: microseconds are taken for milliseconds', 'src/sockopt.blood',
     'let ms = timeout_ns / 1_000_000', 'let ms = timeout_ns / 1_000'),
    ('sockopt: a timeout is only cut down to what 32 bits hold', 'src/sockopt.blood',
     'else if ms > 0x7fff_ffff { 0x7fff_ffff }', 'else if ms > 0xffff_ffff { 0xffff_ffff }'),
    ('sockopt: the option is number 17', 'src/sockopt.blood',
     'pub const TCP_USER_TIMEOUT: i32 = 18', 'pub const TCP_USER_TIMEOUT: i32 = 17'),
    ('sockopt: the option is set at the level of the socket', 'src/sockopt.blood',
     'std.os.set_option(fd, std.os.IPPROTO_TCP, TCP_USER_TIMEOUT, value)', 'std.os.set_option(fd, std.os.SOL_SOCKET, TCP_USER_TIMEOUT, value)'),
    ('sockopt: a value above what an int holds is not cut down', 'src/sockopt.blood',
     'let value = std.num.min(timeout_ms, 0x7fff_ffff).to_i32()', 'let value = timeout_ms.to_i32()'),

    # --- headless.blood: what is asked for ---
    ("headless: a run without --count on a terminal is not refused", "src/headless.blood", "    if options.count.is_none() && to_terminal && !options.json { fail NotYet.TerminalUi }\n", ""),
    ("headless: a run without --count is refused wherever its output goes", "src/headless.blood", "if options.count.is_none() && to_terminal && !options.json {", "if options.count.is_none() && !options.json {"),
    ("headless: a run with --count is refused on a terminal", "src/headless.blood", "if options.count.is_none() && to_terminal && !options.json {", "if to_terminal && !options.json {"),
    ("headless: a refusal names the phase before this one", "src/headless.blood", "is at phase B3 on its way to a beta: $what", "is at phase B1 on its way to a beta: $what"),
    ('headless: the label of a name lacks its address', 'src/headless.blood',
     'let label = if typed { target.clone() } else { "$target (${ip.text()})" }',
     'let label = target.clone()'),
    ('headless: an address is labelled like a name', 'src/headless.blood',
     'let label = if typed { target.clone() } else { "$target (${ip.text()})" }',
     'let label = "$target (${ip.text()})"'),
    ('headless: an address given twice is probed twice', 'src/headless.blood',
     '            if known { continue }\n',
     ''),
    ("headless: a name's addresses stay in the order of the answer", 'src/headless.blood',
     '    addresses.sort_by(in_order)\n',
     ''),
    ('headless: IPv6 addresses come before IPv4', 'src/headless.blood',
     '            .V6(_) => .Less,\n',
     '            .V6(_) => .Greater,\n'),
    ('headless: IPv6 addresses are ordered by their lower half', 'src/headless.blood',
     'first.hi.cmp(second.hi).then(first.lo.cmp(second.lo))',
     'first.lo.cmp(second.lo).then(first.hi.cmp(second.hi))'),
    ('headless: brackets are not taken off an address', 'src/headless.blood',
     '    inner ?? target.clone()\n',
     '    target.clone()\n'),
    ('headless: every endpoint has the same XIDs', 'src/headless.blood',
     'seed.wrapping_add(position.to_u32().wrapping_mul(0x0100_0000))',
     'seed.wrapping_add(position.to_u32().wrapping_mul(0))'),

    # --- headless.blood: what a run may need ---
    # A run no longer keeps its samples, so it has no limit on the number of probes, and the
    # two defects of that limit are gone. Its limits are the ledgers' memory and open files.
    ('headless: the limit on memory is not applied', 'src/headless.blood',
     '    if !need.fits() { fail',
     '    if !need.fits() && endpoints == 0 { fail'),
    ("headless: the limit on memory takes the timeout for the interval", "src/headless.blood",
     "Need.of(endpoints, request.interval_ms.saturating_mul(1_000_000), request.timeout_ms.saturating_mul(1_000_000), request.timetables())", "Need.of(endpoints, request.timeout_ms.saturating_mul(1_000_000), request.interval_ms.saturating_mul(1_000_000), request.timetables())"),
    ('headless: the memory that a refused run could take is rounded down', 'src/headless.blood',
     '${(need.bytes + mib - 1) / mib} MiB', '${need.bytes / mib} MiB'),
    ("headless: one open file for each endpoint", "src/headless.blood",
     "if timetables == 2 { 3 } else { 2 }", "if timetables == 2 { 3 } else { 1 }"),
    ("headless: the open files of a run leave out those beside the endpoints", "src/headless.blood",
     "endpoints.saturating_mul(descriptors_each(timetables)).saturating_add(OTHER_DESCRIPTORS)", "endpoints.saturating_mul(descriptors_each(timetables))"),
    ('headless: seventeen open files beside the endpoints', 'src/headless.blood',
     'pub const OTHER_DESCRIPTORS: u64 = 16', 'pub const OTHER_DESCRIPTORS: u64 = 17'),
    ("headless: a run that needs exactly the open files it may have is refused", "src/headless.blood",
     "if need > limit { fail", "if need >= limit { fail"),
    ("headless: the limit on open files is not applied", "src/headless.blood",
     "if need > limit { fail", "if need > limit && endpoints == 0 { fail"),
    ("headless: the advice on open files forgets that an endpoint needs two", "src/headless.blood",
     "let most = limit.saturating_sub(OTHER_DESCRIPTORS) / each", "let most = limit.saturating_sub(OTHER_DESCRIPTORS)"),
    ('headless: the hard limit on open files is taken for the soft one', 'src/headless.blood',
     'std.text.parse_u64(words[0])?', 'std.text.parse_u64(words[1])?'),
    ('headless: no limit on open files is taken for a limit of none', 'src/headless.blood',
     'let soft: Option<u64> = try { .Some(std.text.parse_u64(words[0])?) } catch { _ => .None }',
     'let soft: Option<u64> = try { .Some(std.text.parse_u64(words[0])?) } catch { _ => .Some(0) }'),

    # --- headless.blood: the run ---
    ('headless: the run starts at once', 'src/headless.blood',
     'let start_ns = std.sys.Clock.now() + START_DELAY_NS',
     'let start_ns = std.sys.Clock.now()'),
    ('headless: the interval in microseconds', 'src/headless.blood',
     '    let interval_ns = request.interval_ms * 1_000_000\n',
     '    let interval_ns = request.interval_ms * 1_000\n'),
    ("headless: the timeout in microseconds", "src/headless.blood",
     "let timeout_ns = request.timeout_ms * 1_000_000", "let timeout_ns = request.timeout_ms * 1_000"),
    ('headless: the endpoints are not staggered', 'src/headless.blood',
     'first_offset_ns: nfspulse.schedule.stagger(position, endpoints.len(), interval_ns),',
     'first_offset_ns: nfspulse.schedule.stagger(0, endpoints.len(), interval_ns),'),
    ('headless: a handshake is due with the NULL probe of its endpoint', 'src/headless.blood',
     'nfspulse.schedule.stagger_handshake(position, endpoints.len(), interval_ns)',
     'nfspulse.schedule.stagger(position, endpoints.len(), interval_ns)'),
    ("headless: the handshakes are made at the probes' interval", 'src/headless.blood',
     '            interval_ns: nfspulse.handshake.INTERVAL_NS,\n', '            interval_ns,\n'),
    ('headless: as many handshakes as probes', 'src/headless.blood',
     '.Some(count) => .Some(nfspulse.handshake.count_for(interval_ns, count)),', '.Some(count) => .Some(count),'),
    ('headless: a run without --count sends one probe', 'src/headless.blood',
     '            limit: request.count,\n', '            limit: .Some(request.count ?? 1),\n'),
    ("headless: a run without --count makes one handshake", "src/headless.blood", "                .None => .None,\n            },\n        }\n", "                .None => .Some(1),\n            },\n        }\n"),
    ('headless: a sentence is printed every time', 'src/headless.blood',
     '            if repeated { continue }\n',
     ''),
    ('headless: a sentence is printed once for all endpoints', 'src/headless.blood',
     '            kept[event.endpoint].last_note = .Some(text.clone())\n',
     '            kept[0].last_note = .Some(text.clone())\n'),
    ("headless: samples are counted under the first endpoint", "src/headless.blood", "                kept[event.endpoint].record(kind, sample)\n", "                kept[0].record(kind, sample)\n"),
    ("headless: handshakes are counted under the first endpoint", "src/headless.blood", "                kept[event.endpoint].handshake.record_handshake(sample)\n", "                kept[0].handshake.record_handshake(sample)\n"),
    ("headless: handshakes are counted with the NULL probes", "src/headless.blood", "                kept[event.endpoint].handshake.record_handshake(sample)\n", "                kept[event.endpoint].null.record_handshake(sample)\n"),
    ('headless: connections made before the run are announced', 'src/headless.blood',
     '.Connected => if running { .Some("connected") } else { .None },',
     '.Connected => .Some("connected"),'),
    ('headless: a refused call is not announced', 'src/headless.blood',
     '            .ErrorReply { why } => .Some(why.message()),',
     '            .ErrorReply { .. } => .None,'),
    ('headless: the events of a turn are kept', 'src/headless.blood',
     '    events.clear()\n}',
     '}'),

    # --- headless.blood: signals, a loop that fails, and the exit status ---
    ('headless: SIGHUP is not watched for', 'src/headless.blood',
     'std.sys.Signals.open([.Int, .Term, .Hup])?', 'std.sys.Signals.open([.Int, .Term])?'),
    ('headless: a signal during the run is not looked for', 'src/headless.blood',
     '.Ok(waiting) => if waiting is .Some(signal) { break Stop.Signal { signal } },', '.Ok(_) => {},'),
    ('headless: a signal before the first probe is taken and forgotten', 'src/headless.blood',
     '        if waiting is .Some(signal) { fail Failure.Interrupted { signal } }\n', ''),
    # Not planted, two defects in the arm of `carry_out` that has a descriptor for the signals:
    # "the reactor's wait does not end when a signal arrives" (the call of `reactor.watch(fd)`
    # taken out; it survived the run of 2027-01-01) and "the run goes on when the descriptor of
    # the signals cannot be watched" (`let _ = try reactor.watch(fd)`). No test can tell: the
    # simulated signals give no descriptor, so that arm is not run, and a layer cannot make a
    # descriptor that comes from the watcher. What the reactor does with a descriptor of its
    # caller's has its own defects, under reactor.blood, and that a run with a long interval
    # stops at once on a signal is tried on the program itself: the case sigint-while-waiting of
    # scripts/output-and-signals.py.
    ('headless: before the first probe, signals that cannot be read are taken for none', 'src/headless.blood',
     'let waiting = signal_waiting(mut reactor, signals, polled) catch { cause => fail Failure.CannotWatchSignals { cause } }',
     'let waiting: Option<std.sys.Signal> = try { signal_waiting(mut reactor, signals, polled)? } catch { _ => .None }'),
    ('headless: the run goes on when the signals can no longer be read', 'src/headless.blood',
     '            .Err(cause) => break Stop.Deaf { cause },\n', '            .Err(_) => {},\n'),
    ('headless: a run that could no longer read its signals ends with success', 'src/headless.blood',
     '; the run ends here")\n            STATUS_ENGINE_FAILED\n', '; the run ends here")\n            STATUS_OK\n'),
    ('headless: a run that could no longer read its signals does not say so', 'src/headless.blood',
     '            notes.note("nfspulse: cannot read the signals that would stop the run: ${cause.kind.message()}; the run ends here")\n',
     '            let _ = cause\n'),
    ('headless: a run that a signal stopped has failed', 'src/headless.blood',
     '            shutdown.hurry(outcome.ended_ns)\n            STATUS_OK\n',
     '            shutdown.hurry(outcome.ended_ns)\n            STATUS_FAILED\n'),
    ('headless: a run stopped before its first probe ends with the status of a failed run', 'src/headless.blood',
     '        .Interrupted { signal } => status_of_signal(signal),\n', '        .Interrupted { .. } => STATUS_FAILED,\n'),
    ('headless: a run stopped before its first probe says so', 'src/headless.blood',
     'if !shutdown.told { notes.note("nfspulse: ${failure.message()}") }',
     'notes.note("nfspulse: ${failure.message()}")'),
    ('headless: the status for a signal is one too low', 'src/headless.blood',
     '(128 + signal.number()).to_u8()', '(127 + signal.number()).to_u8()'),
    ('headless: a loop that failed before the run ends with the status of a failed run', 'src/headless.blood',
     '        .Engine { .. } => STATUS_ENGINE_FAILED,\n', '        .Engine { .. } => STATUS_FAILED,\n'),
    ("headless: a loop that failed during the run ends with success", "src/headless.blood", "are not counted as lost\"\n            })\n            STATUS_ENGINE_FAILED\n", "are not counted as lost\"\n            })\n            STATUS_OK\n"),
    ('headless: a run that can no longer be told to stop ends with success', 'src/headless.blood',
     'the run ends here")\n            STATUS_ENGINE_FAILED\n', 'the run ends here")\n            STATUS_OK\n'),
    ("headless: a loop that failed during the run prints no summary", "src/headless.blood", "are not counted as lost\"\n            })\n            STATUS_ENGINE_FAILED\n", "are not counted as lost\"\n            })\n            return (STATUS_ENGINE_FAILED, shutdown)\n"),
    ('headless: the failure of the loop is not told', 'src/headless.blood',
     '            shutdown.hurry(outcome.ended_ns)\n            notes.note("nfspulse: ${failure.message()}")\n',
     '            shutdown.hurry(outcome.ended_ns)\n            let _ = failure\n'),
    ("headless: the early end of a run is not explained", "src/headless.blood", "                \"nfspulse: the run ended early. The summary covers the probes that had an outcome until then; the others were not measured and are not counted as lost\"\n", "                \"\"\n"),
    ("headless: what a turn reported before it failed is not counted", "src/headless.blood", "        take_in(mut kept, mut log, mut events, true, mut notes)\n        if turned is .Err(failure) { break Stop.Engine { failure } }\n", "        if turned is .Err(failure) { break Stop.Engine { failure } }\n        take_in(mut kept, mut log, mut events, true, mut notes)\n"),
    ('headless: a summary that finds no room is lost in silence', 'src/headless.blood',
     '    if !out.results(text) {\n        notes.note("nfspulse: cannot write the summary: its queue is full")\n        return (if status == STATUS_OK { STATUS_FAILED } else { status }, shutdown)\n    }\n',
     '    let _ = out.results(text)\n'),
    ('headless: a summary that finds no room is a success', 'src/headless.blood',
     'return (if status == STATUS_OK { STATUS_FAILED } else { status }, shutdown)',
     'return (status, shutdown)'),
    ("headless: a summary that could not be written is a success", "src/headless.blood", "cannot write the summary: ${cause.kind.message()}\")\n                final = unless_failed(final, STATUS_FAILED)\n", "cannot write the summary: ${cause.kind.message()}\")\n"),
    ('headless: that the summary could not be written is not told', 'src/headless.blood',
     '        notes.note("nfspulse: cannot write the summary: ${cause.kind.message()}")\n', ''),
    ('headless: a run that ended by itself gives the reader of its summary five seconds', 'src/headless.blood',
     '        .Finished => STATUS_OK,\n',
     '        .Finished => {\n            shutdown.hurry(outcome.ended_ns)\n            STATUS_OK\n        },\n'),
    ('headless: a run that a signal stopped waits for its reader without end', 'src/headless.blood',
     '            shutdown.told = true\n            shutdown.hurry(outcome.ended_ns)\n',
     '            shutdown.told = true\n'),
    ('headless: the signal that stopped the run does not count as the first', 'src/headless.blood',
     '            shutdown.told = true\n            shutdown.hurry(outcome.ended_ns)\n',
     '            shutdown.hurry(outcome.ended_ns)\n'),
    ('headless: a run whose loop failed waits for its reader without end', 'src/headless.blood',
     '        .Engine { failure } => {\n            shutdown.hurry(outcome.ended_ns)\n',
     '        .Engine { failure } => {\n'),
    ('headless: a run without signals waits for its reader without end', 'src/headless.blood',
     '            shutdown.deaf = true\n            shutdown.hurry(outcome.ended_ns)\n',
     '            shutdown.deaf = true\n'),
    ('headless: the time for the end is given again at every reason', 'src/headless.blood',
     'if s.give_up_ns.is_none() { s.give_up_ns = .Some(from_ns + nfspulse.outbox.GRACE_NS) }',
     's.give_up_ns = .Some(from_ns + nfspulse.outbox.GRACE_NS)'),
    ('headless: the first signal while the summary is read starts no time', 'src/headless.blood',
     '                shutdown.told = true\n                shutdown.hurry(std.sys.Clock.now())\n',
     '                shutdown.told = true\n'),
    ('headless: the first signal while the summary is read ends the program', 'src/headless.blood',
     'if shutdown.told { return .Again { signal } }',
     'if true { return .Again { signal } }'),
    ('headless: a second signal is not looked for', 'src/headless.blood',
     'if shutdown.told { return .Again { signal } }',
     'if false { return .Again { signal } }'),
    ('headless: a second signal ends the program with the status it had', 'src/headless.blood',
     '                final = status_of_signal(signal)\n                notes.abandon_with(move out, final)\n',
     '                let _ = signal\n                notes.abandon_with(move out, final)\n'),
    ('headless: signals that fail while the summary is read start no time', 'src/headless.blood',
     '                shutdown.deaf = true\n                shutdown.hurry(std.sys.Clock.now())\n',
     '                shutdown.deaf = true\n'),
    ('headless: signals that fail while the summary is read are a success', 'src/headless.blood',
     'and no longer")\n                final = unless_failed(final, STATUS_ENGINE_FAILED)\n',
     'and no longer")\n'),
    ('headless: no time is left to say that the summary was not read', 'src/headless.blood',
     'priv const TELL_NS: u64 = 250_000_000',
     'priv const TELL_NS: u64 = 0'),
    ('headless: standard error is waited for without end', 'src/headless.blood',
     '    shutdown.hurry(std.sys.Clock.now())\n    loop {\n',
     '    loop {\n'),
    ('headless: a second signal while standard error is read does not count', 'src/headless.blood',
     '                final = status_of_signal(signal)\n                break\n',
     '                let _ = signal\n                break\n'),
    ('headless: a standard error that is left behind ends the program with success', 'src/headless.blood',
     '    notes.abandon(final)\n',
     '    notes.abandon(STATUS_OK)\n'),
    ('headless: the last thing that goes wrong gives the status', 'src/headless.blood',
     'if status == STATUS_OK { other } else { status }\n}',
     'other\n}'),
    # Not planted: what `run_and` does before its output streams exist, and `open_files_limit`.
    # `run_and` starts real threads, and a thread sees only layers without state, so a test
    # cannot run it with a reader that stops. The tests of this file run `probe_and_tell` and
    # `end_output` over outboxes without a writer, which is how they play a reader that never
    # comes. What a stuck reader does to the program itself, over real pipes, is the business of
    # scripts/output-and-signals.py.

    # --- options.blood ---
    ("options: interval bound one too high", "src/options.blood",
     "priv const MAX_INTERVAL_MS: u64 = 1000", "priv const MAX_INTERVAL_MS: u64 = 1001"),
    ("options: timeout of zero accepted", "src/options.blood",
     "priv const MIN_TIMEOUT_MS: u64 = 1", "priv const MIN_TIMEOUT_MS: u64 = 0"),
    ("options: default port 2048", "src/options.blood",
     'value_name: "PORT", default: "2049"', 'value_name: "PORT", default: "2048"'),
    ("options: default interval of a second", "src/options.blood",
     'value_name: "MS", default: "100"', 'value_name: "MS", default: "1000"'),

    # --- portmap.blood ---
    ("portmap: asks for the UDP port", "src/portmap.blood",
     "    out.push_u32_be(PROTOCOL_TCP)\n", "    out.push_u32_be(17)\n"),
    ("portmap: program and version swapped", "src/portmap.blood",
     "    out.push_u32_be(program)\n    out.push_u32_be(version)\n", "    out.push_u32_be(version)\n    out.push_u32_be(program)\n"),
    ("portmap: a port above 65535 is cut to 16 bits", "src/portmap.blood",
     "    if value > 65535 { fail Malformed.NotAPort { value } }\n", ""),
    ("portmap: port 65535 refused", "src/portmap.blood",
     "if value > 65535 {", "if value >= 65535 {"),
    ("portmap: zero is a port", "src/portmap.blood",
     "if value == 0 { .None } else { .Some(value.to_u16()) }", ".Some(value.to_u16())"),
    ("portmap: bytes after the port accepted", "src/portmap.blood",
     "    nfspulse.xdr.finish(r) catch { cause => fail Malformed.Xdr { cause } }\n", ""),

    # --- mount.blood ---
    ("mount: a path one byte too long is accepted", "src/mount.blood",
     "if path.len() > MAX_PATH_LENGTH {", "if path.len() > MAX_PATH_LENGTH + 1 {"),
    ("mount: an empty path is accepted", "src/mount.blood",
     "    if path.len() == 0 { fail BadPath.Empty }\n", ""),
    ("mount: a refusal is taken for a handle", "src/mount.blood",
     "if raw != STATUS_OK {", "if raw > 99 {"),
    ("mount: bytes after a refusal accepted", "src/mount.blood",
     "        nfspulse.xdr.finish(r)?\n        return Granted.Refused", "        return Granted.Refused"),
    ("mount: bytes after the flavors accepted", "src/mount.blood",
     "let _ = nfspulse.xdr.u32(mut r)? }\n    nfspulse.xdr.finish(r)?\n", "let _ = nfspulse.xdr.u32(mut r)? }\n"),
    ("mount: the list of flavors is not read", "src/mount.blood",
     "    for _ in 0..flavors { let _ = nfspulse.xdr.u32(mut r)? }\n", "    let _ = flavors\n"),
    ("mount: the results of UMNT are not checked", "src/mount.blood",
     "    nfspulse.xdr.finish(std.bytes.Reader.new(results)) catch { cause => fail Malformed { cause } }\n", ""),
    ("mount: NOENT is about who is asking", "src/mount.blood",
     "s.raw == STATUS_NOT_OWNER || s.raw == STATUS_ACCESS_DENIED", "s.raw == STATUS_NOT_OWNER || s.raw == STATUS_ACCESS_DENIED || s.raw == STATUS_NO_SUCH_PATH"),
    ("mount: PERM is not about who is asking", "src/mount.blood",
     "s.raw == STATUS_NOT_OWNER || s.raw == STATUS_ACCESS_DENIED", "s.raw == STATUS_ACCESS_DENIED"),

    # --- nfs3.blood, the part for GETATTR ---
    ("nfs3: a status is taken for success", "src/nfs3.blood",
     "if raw != STATUS_OK {\n        end(r)?", "if raw > 10_005 {\n        end(r)?"),
    ("nfs3: bytes after a status accepted", "src/nfs3.blood",
     "if raw != STATUS_OK {\n        end(r)?\n", "if raw != STATUS_OK {\n"),
    ("nfs3: file type 0 accepted", "src/nfs3.blood",
     "file_type < FIRST_FILE_TYPE || ", ""),
    ("nfs3: file type 8 accepted", "src/nfs3.blood",
     " || file_type > LAST_FILE_TYPE", " || file_type > LAST_FILE_TYPE + 1"),
    ("nfs3: attributes without the last time accepted", "src/nfs3.blood",
     "for _ in 0..6u64 { let _ = word(mut r)? }\n    end(r)?\n", "for _ in 0..4u64 { let _ = word(mut r)? }\n"),
    ("nfs3: bytes after the attributes accepted", "src/nfs3.blood",
     "for _ in 0..6u64 { let _ = word(mut r)? }\n    end(r)?\n", "for _ in 0..6u64 { let _ = word(mut r)? }\n"),

    # --- identity.blood ---
    ("identity: the real id, not the effective one", "src/identity.blood",
     "EFFECTIVE_ID_COLUMN: u64 = 1", "EFFECTIVE_ID_COLUMN: u64 = 0"),
    ("identity: the group is the user", "src/identity.blood",
     "effective_id(status, GROUP_IDS_LABEL)?", "effective_id(status, USER_IDS_LABEL)?"),
    ("identity: the host name keeps its line end", "src/identity.blood",
     "std.text.trim(host_name)", "host_name"),
    ("identity: an id beyond 32 bits is cut", "src/identity.blood",
     "if number <= std.u32.MAX.to_u64() { return number.to_u32() }", "return (number & 0xffff_ffff).to_u32()"),

    # --- connection.blood ---
    ("connection: the search starts a port too low", "src/connection.blood",
     "Ports { next: HIGHEST_RESERVED, taken", "Ports { next: HIGHEST_RESERVED - 1, taken"),
    ("connection: the search goes up", "src/connection.blood",
     "{ HIGHEST_RESERVED } else { port - 1 }", "{ HIGHEST_RESERVED } else { port + 1 }"),
    ("connection: a turn tries as many ports as there are", "src/connection.blood",
     "        p.tries_left -= 1\n", ""),
    ("connection: a new turn has no more tries", "src/connection.blood",
     "    p.tries_left = TRIES_PER_TURN\n", "    p.tries_left = p.tries_left\n"),
    ("connection: the port to avoid is taken like any other", "src/connection.blood",
     "            if avoid == .Some(port) { continue }\n", ""),
    ("connection: the port to avoid is never taken", "src/connection.blood",
     "if p.taken + 1 == CHOICES { avoid } else { .None }", ".None"),
    ("connection: a search that found nothing is not forgotten", "src/connection.blood",
     "            p.taken = 0\n            fail Failure.NoneFree", "            fail Failure.NoneFree"),
    ("connection: a free port does not end a row of taken ones", "src/connection.blood",
     "                p.taken = 0\n                return .Port { port }", "                return .Port { port }"),
    ("connection: EPERM is a fault of the socket", "src/connection.blood",
     "cause.kind is .Denied || cause.kind is .NotPermitted", "cause.kind is .Denied"),
    ("connection: EACCES is a fault of the socket", "src/connection.blood",
     "cause.kind is .Denied || cause.kind is .NotPermitted", "cause.kind is .NotPermitted"),
    ("connection: any fault of bind means that the port is taken", "src/connection.blood",
     "                if !is(cause, std.os.EADDRINUSE) { fail Failure.Socket { cause } }\n", ""),
    ("connection: a socket without a port stays open", "src/connection.blood",
     "            .NotYet => {\n                std.sys.Net.close_quiet(move fd)\n                return .NotYet", "            .NotYet => {\n                std.mem.forget(move fd)\n                return .NotYet"),
    ("connection: a reserved port blocks the program while it connects", "src/connection.blood",
     "std.sys.Net.set_nonblocking(fd, true)", "std.sys.Net.set_nonblocking(fd, false)"),
    ("connection: a reserved port is not remembered", "src/connection.blood",
     "return Started.InProgress { fd: move fd, source_port: .Some(port) }", "return Started.InProgress { fd: move fd, source_port: .None }"),
    ("connection: an attempt under way from a reserved port is a failure", "src/connection.blood",
     "            if is_under_way(cause) { return", "            if is_under_way(cause) && port == 0 { return"),
    ("connection: a server that refuses is a fault of this machine", "src/connection.blood",
     "        .Connect { .. } => false,\n        _ => true,\n", "        _ => true,\n"),

    # --- root_handle.blood ---
    ("root_handle: --mount-port is not used", "src/root_handle.blood",
     ".Fixed { port } => f.ask(.Mount, port),", ".Fixed { port } => f.ask(.PortMapper, port),"),
    ("root_handle: MOUNT is asked on the port mapper's port", "src/root_handle.blood",
     "    f.asked = at_port(f.server, port)\n", "    f.asked = at_port(f.server, if step == .Mount { nfspulse.portmap.PORT } else { port })\n"),
    ("root_handle: an IPv6 address loses its scope", "src/root_handle.blood",
     ".V6 { ip, scope_id, .. } => .V6 { ip, port, scope_id },", ".V6 { ip, .. } => .V6 { ip, port, scope_id: 0 },"),
    ("root_handle: the port mapper is asked from a reserved port", "src/root_handle.blood",
     "if f.step == .PortMapper { .Ephemeral } else { f.export.source_port }", "f.export.source_port"),
    ("root_handle: MOUNT is asked from any port", "src/root_handle.blood",
     "if f.step == .PortMapper { .Ephemeral } else { f.export.source_port }", ".Ephemeral"),
    ("root_handle: every call has the same XID", "src/root_handle.blood",
     "f.xid.raw.wrapping_add(1)", "f.xid.raw"),
    ("root_handle: MOUNT is asked without a credential", "src/root_handle.blood",
     "nfspulse.mount.MNT, f.export.credential,", "nfspulse.mount.MNT, .None,"),
    ("root_handle: UMNT carries no credential", "src/root_handle.blood",
     "nfspulse.mount.UMNT, f.export.credential,", "nfspulse.mount.UMNT, .None,"),
    ("root_handle: a call has no time limit", "src/root_handle.blood",
     "    f.give_up_ns = std.sys.Clock.now() + f.timeout_ns\n    let written", "    f.give_up_ns = std.u64.MAX\n    let written"),
    ("root_handle: an attempt to connect has no time limit", "src/root_handle.blood",
     "                        f.give_up_ns = std.sys.Clock.now() + f.timeout_ns\n", "                        f.give_up_ns = std.u64.MAX\n"),
    ("root_handle: a call is given up a nanosecond early", "src/root_handle.blood",
     "    if std.sys.Clock.now() < at_ns { return .Nothing }\n", "    if std.sys.Clock.now() + 1 < at_ns { return .Nothing }\n"),
    ("root_handle: a handle is lost when UMNT fails", "src/root_handle.blood",
     "    if step == .Unmount { return f.finish(mut poller, mut generation, .Some(StillListed.Call { why })) }\n", ""),
    ("root_handle: a closed socket keeps its name in the poller", "src/root_handle.blood",
     "    generation = nfspulse.endpoint.next_generation(generation)\n", ""),
    ("root_handle: a server that refused may be tried again", "src/root_handle.blood",
     "        .Refused { .. } => false,\n    }\n}\n", "        .Refused { .. } => true,\n    }\n}\n"),
    ("root_handle: a silent MOUNT service ends the program", "src/root_handle.blood",
     ".MountCall { why, .. } => why.is_silence(),", ".MountCall { .. } => false,"),
    ("root_handle: a port mapper that is out of reach ends the program", "src/root_handle.blood",
     ".PortMapperUnreachable { why, .. } => !why.is_local(),", ".PortMapperUnreachable { .. } => false,"),
    ("root_handle: the advice after --reserved-port is to use --reserved-port", "src/root_handle.blood",
     '        .Reserved => "Check that', '        .Reserved => "Run nfspulse as root with --reserved-port. Check that'),

    # --- prober.blood, the part for GETATTR ---
    ("prober: a GETATTR reply is judged as NULL's", "src/prober.blood",
     "        .Getattr => try nfspulse.nfs3.check_getattr_result(results),\n", "        .Getattr => match try nfspulse.nfs3.check_null_result(results) {\n            .Ok(_) => .Ok(.None),\n            .Err(why) => .Err(why),\n        },\n"),
    ("prober: a GETATTR that failed is answered", "src/prober.blood",
     ".Some(status) => .ErrorReply { why: .Failed { status } },", ".Some(_) => .Answered { latency_ns: received_ns - flight.sent_ns },"),
    ("prober: a refused GETATTR is told as NULL", "src/prober.blood",
     ".ErrorReply { why: .Rejected { kind: flight.kind, why } }", ".ErrorReply { why: .Rejected { kind: .Null, why } }"),

    # --- endpoint.blood, the parts for an export ---
    ("endpoint: both timetables at the same moments", "src/endpoint.blood",
     "nfspulse.schedule.Schedule.new(timetable.half_an_interval_later(), start_ns)", "nfspulse.schedule.Schedule.new(timetable, start_ns)"),
    ("endpoint: GETATTR probes without an export", "src/endpoint.blood",
     "        .Unasked => false,\n        _ => true,\n", "        _ => true,\n"),
    ("endpoint: no GETATTR probes with an export", "src/endpoint.blood",
     "    if e.asks_for_attributes() { e.second =", "    if e.asks_for_attributes() && e.timeout_ns == 0 { e.second ="),
    ("endpoint: the later of two slots goes first", "src/endpoint.blood",
     "if getattr.due_ns < null.due_ns {", "if getattr.due_ns > null.due_ns {"),
    ("endpoint: GETATTR slots wait until the NULL probes are over", "src/endpoint.blood",
     "if getattr.due_ns < null.due_ns {", "if getattr.due_ns < 1 {"),
    ("endpoint: a GETATTR slot is taken from the other timetable", "src/endpoint.blood",
     ".Getattr => e.second.take_due(now_ns),", ".Getattr => e.schedule.take_due(now_ns),"),
    ("endpoint: finished before the last GETATTR", "src/endpoint.blood",
     "e.schedule.is_finished() && e.second.is_finished() &&", "e.schedule.is_finished() &&"),
    ("endpoint: GETATTR without the credential", "src/endpoint.blood",
     "nfspulse.nfs3.GETATTR, credential, arguments)", "nfspulse.nfs3.GETATTR, .None, arguments)"),
    ("endpoint: GETATTR without the handle", "src/endpoint.blood",
     "nfspulse.nfs3.GETATTR, credential, arguments)", 'nfspulse.nfs3.GETATTR, credential, b"")'),
    ("endpoint: every call is noted as NULL", "src/endpoint.blood",
     "                kind: next.kind,\n                slot: slot.number,", "                kind: .Null,\n                slot: slot.number,"),
    ("endpoint: every probe without a call is NULL", "src/endpoint.blood",
     "what: .Probe { kind: next.kind, sample, xid }", "what: .Probe { kind: .Null, sample, xid }"),
    ("endpoint: up without the handle", "src/endpoint.blood",
     "    if !e.lacks_handle() {\n", "    if !e.lacks_handle() || e.timeout_ns > 0 {\n"),
    ("endpoint: the fetch spares nothing", "src/endpoint.blood",
     "if e.state() == .Connecting || e.state() == .Waiting {", "if e.state() == .Connecting {"),
    ("endpoint: a failed fetch keeps the connection open", "src/endpoint.blood",
     "            e.swap_link(mut poller, .Down)\n            e.attempt_failed(.Handle { why }, mut out)\n", "            e.attempt_failed(.Handle { why }, mut out)\n"),
    ("endpoint: a failed fetch is not told", "src/endpoint.blood",
     "            e.attempt_failed(.Handle { why }, mut out)\n", "            let _ = why\n            let _ = e.plan_retry()\n"),
    ("endpoint: the handle is forgotten with the connection", "src/endpoint.blood",
     "    e.swap_link(mut poller, .Down)\n    // There can be tens of thousands of them.", "    e.swap_link(mut poller, .Down)\n    e.set_root(.Unasked)\n    // There can be tens of thousands of them."),
    ("endpoint: nobody is told that the client is still listed", "src/endpoint.blood",
     "            if move still_listed is .Some(why) { out.push(Event { endpoint: e.index, what: .StillListed { why } }) }\n", ""),
    ("endpoint: a retired endpoint goes on fetching", "src/endpoint.blood",
     "    let _ = e.fetch(mut poller, mut ports, .Stop)\n", ""),
    ("endpoint: the wait ignores the time limit of the fetch", "src/endpoint.blood",
     "        .Fetch { at_ns } => if at_ns < wake_ns { wake_ns = at_ns },\n", "        .Fetch { .. } => {},\n"),
    ("endpoint: the last source port is not avoided", "src/endpoint.blood",
     "e.source_port, e.latest_port, e.timeout_ns)", "e.source_port, .None, e.timeout_ns)"),
    ("endpoint: every connection leaves from any port", "src/endpoint.blood",
     "nfspulse.connection.start(mut ports, address, e.source_port,", "nfspulse.connection.start(mut ports, address, .Ephemeral,"),
    ("endpoint: a search for a port that is not over is given up", "src/endpoint.blood",
     "        .NotYet => e.retry_ns = .Some(0),\n", "        .NotYet => e.retry_ns = .None,\n"),
    ("endpoint: a fetch under way is not waited for before the run", "src/endpoint.blood",
     "        .Connecting { .. } => true,\n        .Waiting { .. } => true,\n", "        .Connecting { .. } => true,\n        .Waiting { .. } => false,\n"),

    # --- endpoint.blood, connections that are used up ---
    ("endpoint: a connection is never replaced", "src/endpoint.blood",
     "if e.calls < e.most_calls || e.state() != .Up", "if e.calls < std.u64.MAX || e.state() != .Up"),
    ("endpoint: a connection carries one call more than it may", "src/endpoint.blood",
     "if e.calls < e.most_calls || e.state() != .Up", "if e.calls <= e.most_calls || e.state() != .Up"),
    ("endpoint: calls are not counted", "src/endpoint.blood",
     "            e.calls += 1\n", ""),
    ("endpoint: a new connection goes on counting", "src/endpoint.blood",
     "    e.calls = 0\n", ""),
    ("endpoint: a connection is replaced with calls in flight", "src/endpoint.blood",
     "    if e.flights.open() == 0 {\n        e.swap_link(mut poller, .Down)\n        e.replacing = true", "    if e.flights.open() < 100 {\n        e.swap_link(mut poller, .Down)\n        e.replacing = true"),
    ("endpoint: the slots do not wait for the new connection", "src/endpoint.blood",
     "        e.replacing = true\n", ""),
    ("endpoint: the slots wait for ever after a failed replacement", "src/endpoint.blood",
     "    // reach, and the endpoint is down like any other.\n    e.replacing = false\n", "    // reach, and the endpoint is down like any other.\n"),
    ("endpoint: a replacement is told like a new connection", "src/endpoint.blood",
     "        e.replacing = false\n        return\n    }\n", "        e.replacing = false\n    }\n"),
    ("endpoint: a connection without a gap is never given up", "src/endpoint.blood",
     "    if e.calls < e.most_calls.saturating_add(e.patience) { return false }\n", "    if e.calls < std.u64.MAX { return false }\n"),
    ("endpoint: a connection without a gap is given up at once", "src/endpoint.blood",
     "    if e.calls < e.most_calls.saturating_add(e.patience) { return false }\n", ""),
    ("endpoint: the wait does not count that the slots are held", "src/endpoint.blood",
     "    if !e.holds_slots() {\n        if e.next_slot()", "    if !e.retired {\n        if e.next_slot()"),

    # --- reactor.blood, the part for source ports ---
    ("reactor: a turn has no new tries for a source port", "src/reactor.blood",
     "    r.ports.new_turn()\n", ""),

    # --- summary.blood, the part for GETATTR ---
    ("layers: the metadata layer is the whole of GETATTR", "src/layers.blood",
     "metadata: thickness(b.rpc_top, b.metadata_top)", "metadata: b.metadata_top"),
    ("layers: the rpc layer may lie above GETATTR's median", "src/layers.blood",
     "let rpc_top = at_most(null_ns, getattr_ns)", "let rpc_top = null_ns"),
    ("layers: without NULL the network layer may lie above GETATTR", "src/layers.blood",
     "if rpc_top.is_some() { rpc_top } else { getattr_ns }", "rpc_top"),
    ("summary: no row for GETATTR", "src/summary.blood",
     '                text.push_line(row("getattr", getattr))\n', ""),
    ("summary: the metadata layer is not shown", "src/summary.blood",
     'if with_metadata { "$line   metadata', 'if with_metadata && line == "" { "$line   metadata'),
    ("summary: a metadata layer without an export", "src/summary.blood",
     ".None => text.push_line(layers_row(nfspulse.layers.layers_of(part.handshake.median(), part.null.median(), .None), false)),", ".None => text.push_line(layers_row(nfspulse.layers.layers_of(part.handshake.median(), part.null.median(), .None), true)),"),

    # --- headless.blood, the parts for an export ---
    ("headless: GETATTR probes are counted as NULL", "src/headless.blood",
     "                    tally.record(sample)\n", "                    k.null.record(sample)\n"),
    ("headless: the ledger of an export is counted as one timetable", "src/headless.blood",
     "    if r.export.is_some() { 2 } else { 1 }", "    if r.export.is_some() { 1 } else { 1 }"),
    ("headless: the connection of the fetch is not counted", "src/headless.blood",
     "if timetables == 2 { 3 } else { 2 }", "if timetables == 2 { 2 } else { 2 }"),
    ("headless: --mount-port is ignored", "src/headless.blood",
     "        .Some(port) => .Fixed { port },\n        .None => .AskPortMapper", "        .Some(_) => .AskPortMapper { port: nfspulse.portmap.PORT },\n        .None => .AskPortMapper"),
    ("headless: --reserved-port is ignored", "src/headless.blood",
     "if options.reserved_port { .Reserved } else { .Ephemeral }", "if options.reserved_port { .Ephemeral } else { .Ephemeral }"),
    ("headless: a refused export does not end the program", "src/headless.blood",
     "    if hopeless(endpoints, events) is .Some(failure) { fail failure }\n    check_mount_port", "    check_mount_port"),
    ("headless: an endpoint that is out of reach ends the program", "src/headless.blood",
     "        if why.may_pass() { continue }\n", ""),
    ("headless: the last endpoint that cannot start is named", "src/headless.blood",
     "            .Some(found) => events[at].endpoint < events[found].endpoint,\n            .None => true,\n        }\n        if earlier { first = .Some(at) }\n    }\n    let .Some(at) = first else { return .None }", "            .Some(found) => events[at].endpoint > events[found].endpoint,\n            .None => true,\n        }\n        if earlier { first = .Some(at) }\n    }\n    let .Some(at) = first else { return .None }"),
    ("headless: a wrong --mount-port is not noticed", "src/headless.blood",
     "    check_mount_port(request, endpoints, events)?\n", ""),
    ("headless: one handle does not prove the port", "src/headless.blood",
     "            .Connected => return,\n", "            .Connected => {},\n"),
    ("headless: an NFS port that is out of reach speaks against the MOUNT port", "src/headless.blood",
     ".CannotConnect { why, .. } => if why is .Handle { .. } {", '.CannotConnect { why, .. } => if why.message("") != "" {'),
    ("headless: nobody is told that the client is still listed", "src/headless.blood",
     "        .StillListed { why } => .Some(why.message()),\n", "        .StillListed { .. } => .None,\n"),
    ("headless: endpoints are not given the export", "src/headless.blood",
     "        if export is .Some(wanted) { endpoint.with_export(wanted.clone()) }\n", "        let _ = export\n"),
    ("headless: endpoints are not given the source port", "src/headless.blood",
     "        endpoint.leave_from(request.source_port)\n", ""),

    # --- options.blood, the export ---
    ("options: the last of several paths is not checked", "src/options.blood",
     "        let path = nfspulse.mount.ExportPath.new(text) catch { why => fail cli.ValueError { text, detail: why.message() } }\n", '        let path = nfspulse.mount.ExportPath.new(text) catch { _ => fail cli.ValueError { text, detail: "" } }\n'),

    # --- history.blood ---
    ("history: latencies are kept in the order they came", "src/history.blood", "    if at == p.latencies.len() {\n", "    if at <= p.latencies.len() {\n"),
    ("history: a percentile is rounded down", "src/history.blood", "(count * percent + 99) / 100, 1)", "(count * percent) / 100, 1)"),
    ("history: a percentile of few values has no rank", "src/history.blood", "    std.num.max((count * percent + 99) / 100, 1)\n", "    std.num.max((count * percent + 99) / 100, 2)\n"),
    ("history: the fastest is the slowest", "src/history.blood", ".Some(p.latencies[0]) }", ".Some(p.latencies[p.latencies.len() - 1]) }"),
    ("history: a second without probes is unanswered", "src/history.blood", "    p.latencies.len() == 0 && p.probes() > 0\n", "    p.latencies.len() == 0\n"),
    ("history: one answer does not count against lost ones", "src/history.blood", "    p.latencies.len() == 0 && p.probes() > 0\n", "    p.lost > 0\n"),
    ("history: an error reply is a lost probe", "src/history.blood", "if refused { p.error_replies += 1 } else { p.lost += 1 }", "if refused { p.lost += 1 } else { p.lost += 1 }"),
    ("history: late sends are not counted", "src/history.blood", "    if sent_late { p.late_sends += 1 }\n", ""),
    ("history: error replies are no probes", "src/history.blood", "    p.latencies.len() + p.lost + p.error_replies\n", "    p.latencies.len() + p.lost\n"),
    ("history: GETATTR probes are counted as NULL", "src/history.blood", "        .Getattr => h.seconds[at].getattr.count(", "        .Getattr => h.seconds[at].null.count("),
    ("history: a refused handshake is lost", "src/history.blood", "sample.outcome is .Refused, sample.sent_late)", "false, sample.sent_late)"),
    ("history: a sample of a discarded second is put into the first one kept", "src/history.blood", "    if number < h.first { return .None }\n    let at = number - h.first\n", "    let at = number.saturating_sub(h.first)\n"),
    ("history: discarding forgets which second is the first", "src/history.blood", "    h.first = number\n", ""),
    ("history: discarding keeps one second too few", "src/history.blood", "h.seconds.drop_front(std.num.min(number - h.first, h.seconds.len()))", "h.seconds.drop_front(std.num.min(number - h.first + 1, h.seconds.len()))"),
    ("history: a band below the known edge is given to its layer", "src/history.blood", "band: if floor_is_lower_edge { layer } else { .Unknown }", "band: layer"),
    ("history: once unknown, always unknown", "src/history.blood", "        floor_ns = top_ns\n        floor_is_lower_edge = true\n", "        floor_ns = top_ns\n"),
    ("history: a band has the height of its edge", "src/history.blood", "top_ns.saturating_sub(floor_ns)", "top_ns"),
    ("history: of two equal bands the upper is the thickest", "src/history.blood", "segment.thickness_ns > most.thickness_ns", "segment.thickness_ns >= most.thickness_ns"),
    ("history: a column with a mark is blank", "src/history.blood", "    c.segments.len() == 0 && !c.is_unanswered\n", "    c.segments.len() == 0\n"),
    ("history: the loss is a share and not percent", "src/history.blood", "w.lost.to_f64() * 100.0 /", "w.lost.to_f64() /"),
    ("history: no probes is no loss", "src/history.blood", "    if w.probes == 0 { return .None }\n", "    if w.probes == 0 { return .Some(0.0) }\n"),
    ("history: the search for a percentile ends one too high", "src/history.blood", "if below >= rank { highest = middle }", "if below > rank { highest = middle }"),
    ("history: the window begins a second late", "src/history.blood", "    let begin = std.num.min(from.saturating_sub(h.first), h.seconds.len())\n", "    let begin = std.num.min(from.saturating_sub(h.first) + 1, h.seconds.len())\n"),
    ("history: the window ends a second early", "src/history.blood", "    let end = std.num.min(to.saturating_sub(h.first), h.seconds.len())\n", "    let end = std.num.min(to.saturating_sub(h.first + 1), h.seconds.len())\n"),
    ("history: the median of a run with an export is that of NULL", "src/history.blood", "if h.with_export { getattr } else { null }", "if h.with_export { null } else { null }"),
    ("history: the high percentile is the 90th", "src/history.blood", "h.percentile_of(h.deepest(), from, to, 99)", "h.percentile_of(h.deepest(), from, to, 90)"),
    ("history: lost probes of the window are not counted", "src/history.blood", "            lost += one.lost\n", ""),

    # --- slowness.blood ---
    ("slowness: twice as slow is slow", "src/slowness.blood", "pub const SLOW_FACTOR: u64 = 3\n", "pub const SLOW_FACTOR: u64 = 2\n"),
    ("slowness: the margin does not count", "src/slowness.blood", " && own_ns >= median_ns + SLOW_MARGIN_NS\n", "\n"),
    ("slowness: the margin itself is not enough", "src/slowness.blood", "own_ns >= median_ns + SLOW_MARGIN_NS", "own_ns > median_ns + SLOW_MARGIN_NS"),
    ("slowness: exactly the factor is enough", "src/slowness.blood", "own_ns > median_ns * SLOW_FACTOR", "own_ns >= median_ns * SLOW_FACTOR"),
    ("slowness: one slow second is enough", "src/slowness.blood", "        if !is_slow_in(recent, endpoint, second, layer) { return false }\n    }\n    true\n", "        if is_slow_in(recent, endpoint, second, layer) { return true }\n    }\n    false\n"),
    ("slowness: an endpoint is its own peer", "src/slowness.blood", "        if peer == endpoint { continue }\n", ""),
    ("slowness: one peer with a value is enough", "src/slowness.blood", "    if peers.len() + 1 < MIN_ENDPOINTS { return false }\n", "    if peers.len() == 0 { return false }\n"),
    ("slowness: two endpoints are compared", "src/slowness.blood", "recent.len() < MIN_ENDPOINTS || ", ""),
    ("slowness: no second is slow in every second", "src/slowness.blood", " || recent[0].len() == 0", ""),
    ("slowness: of two in the middle the upper counts", "src/slowness.blood", "(values[middle - 1] + values[middle]) / 2", "values[middle]"),
    ("slowness: the peers are not sorted", "src/slowness.blood", "    values.sort_u64()\n", ""),

    # --- schedule.blood, the count of slots ---
    ("schedule: a slot on the edge belongs to both seconds", "src/schedule.blood", "(elapsed_ns - t.first_offset_ns - 1) / t.interval_ns + 1", "(elapsed_ns - t.first_offset_ns) / t.interval_ns + 1"),
    ("schedule: the count of slots has no end", "src/schedule.blood", "        .Some(limit) => std.num.min(slots, limit),\n", "        .Some(_) => slots,\n"),

    # --- second_log.blood ---
    ("second log: a line does not wait for its last probe", "src/second_log.blood", "e.history.known(second, probe) < e.scheduled(second, probe)", "e.history.known(second, probe) + 1 < e.scheduled(second, probe)"),
    ("second log: only NULL probes are waited for", "src/second_log.blood", "    for probe in nfspulse.history.PROBES {\n        if e.history.known(", "    for probe in [nfspulse.history.Probe.Null] {\n        if e.history.known("),
    ("second log: a second without probes ends the lines before the run does", "src/second_log.blood", "            if l.endpoints[at].scheduled(second, probe) > 0 { return true }\n", "            if l.endpoints[at].scheduled(second, probe) > 1 { return true }\n"),
    ("second log: lines go on for ever", "src/second_log.blood", "    if l.done == 0 && !l.has_probes(l.second) { return .Waiting }\n", ""),
    ("second log: a step does a whole line", "src/second_log.blood", "        if added == ENDPOINTS_PER_STEP { return .More }\n", ""),
    ("second log: a line that is begun starts again", "src/second_log.blood", "        l.done += 1\n        added += 1\n", "        added += 1\n        l.done = if added == ENDPOINTS_PER_STEP && l.done + 1 < l.endpoints.len() { 0 } else { l.done + 1 }\n"),
    ("second log: nothing is discarded", "src/second_log.blood", "        l.endpoints[at].history.discard_before(l.second + 1)\n", ""),
    ("second log: GETATTR is told of in every run", "src/second_log.blood", "getattr: if with_export { .Some(figures_of(second.getattr)) } else { .None }", "getattr: .Some(figures_of(second.getattr))"),
    ("second log: the time does not go on", "src/second_log.blood", "second.saturating_mul(nfspulse.history.SECOND_NS)) / 1_000_000}", "0) / 1_000_000}"),
    ("second log: the median is the slowest", "src/second_log.blood", "        median_ns: second.median(),\n", "        median_ns: second.slowest(),\n"),
    ("second log: the objects are not separated", "src/second_log.blood", '            l.line.push_str(",")\n', ""),
    ("second log: late sends are left at zero", "src/second_log.blood", "        late_sends: second.late_sends,\n", "        late_sends: 0,\n"),

    # --- outbox.blood, the room ---
    ("outbox: bytes do not count", "src/outbox.blood", "    if length > 0 && o.waiting_bytes.saturating_add(text.len()) > o.room.bytes { return false }\n", ""),
    ("outbox: a text that is too long is never taken", "src/outbox.blood", "    if length > 0 && o.waiting_bytes", "    if o.waiting_bytes"),
    ("outbox: what was written still counts", "src/outbox.blood", "        o.waiting_bytes -= bytes\n", ""),
    ("outbox: a reader that is gone is not noticed", "src/outbox.blood", "        o.gone = true\n", ""),

    # --- headless.blood, the lines ---
    ("headless: no lines at the end of a run", "src/headless.blood", "        _ => match offer_lines(mut log, mut out, std.u64.MAX) {\n", "        _ => match offer_lines(mut log, mut out, 0) {\n"),
    ("headless: JSON lines are followed by a summary", "src/headless.blood", "    if prepared.request.json {\n        if epilogue(outcome) is .Some(line) { notes.note(line) }\n        return (status, shutdown)\n    }\n", ""),
    ("headless: a full queue leaves a line out", "src/headless.blood", "return .Over { stop: if out.is_over() { .ReaderGone } else { .Unread } }", "return .UpToDate"),
    ("headless: a reader that left is a failure", "src/headless.blood", "            .JsonLines => if cause.kind != .BrokenPipe {\n", "            .JsonLines => {\n"),
    ("headless: a full disk is no failure", "src/headless.blood", "            .JsonLines => if cause.kind != .BrokenPipe {\n", "            .JsonLines => if false {\n"),
    ("headless: lines that are behind wait for the next probe", "src/headless.blood", "            .Behind => reactor.do_not_sleep(),\n", "            .Behind => {},\n"),
    ("headless: the first line is a moment early", "src/headless.blood", "std.time.Timestamp { ns: began.ns + START_DELAY_NS.to_i64() }", "std.time.Timestamp { ns: began.ns }"),
    ("headless: the GETATTR timetable of the lines is that of NULL", "src/headless.blood", ".Some(nulls.half_an_interval_later())", ".Some(nulls)"),
]

# The defects above that take a second change, in the same file or in another.
EXTRA = {
    "endpoint: what is left of a record goes to the next connection": (
        "src/endpoint.blood",
        "    e.assembler.reset()\n    e.read_ns = .None\n    e.counters.lost_links += 1\n",
        "    e.read_ns = .None\n    e.counters.lost_links += 1\n",
    ),
    "reactor: a report for a handshake's socket goes to the RPC connection, and the other way round": (
        "src/reactor.blood",
        "            .Handshake => match r.shakers[at].ready(",
        "            .Rpc => match r.shakers[at].ready(",
    ),
    "handshake: a handshake is made however far behind its slot": (
        "src/handshake.blood",
        "    if nfspulse.prober.is_too_late_to_send(slot.due_ns, started_ns, s.timeout_ns) {",
        "    if false {",
    ),
}


def planted(text, old, new):
    """`text` with the one `old` replaced by `new`, or None if `old` is not there exactly once."""
    if old == new or text.count(old) != 1:
        return None
    return text.replace(old, new)


def plant(root, path, old, new):
    full = os.path.join(root, path)
    with open(full, encoding="utf-8") as handle:
        text = planted(handle.read(), old, new)
    if text is None:
        return False
    with open(full, "w", encoding="utf-8") as handle:
        handle.write(text)
    return True


def plants(name, path, old, new):
    """Whether the defect, and its second change if it has one, can be planted in the sources."""
    texts = {}

    def change(path, old, new):
        if path not in texts:
            with open(os.path.join(HERE, path), encoding="utf-8") as handle:
                texts[path] = handle.read()
        texts[path] = planted(texts[path], old, new)
        return texts[path] is not None

    return change(path, old, new) and (name not in EXTRA or change(*EXTRA[name]))


def stop_with_descendants(pid):
    """Stops a process and every process below it.

    `blood test` runs the tests in programs of their own, each in its own process group. When
    `blood test` alone is stopped they live on, and one that loops keeps a CPU busy for ever.
    So the whole tree is found first, while its parent links are intact, and then stopped.
    """
    children = {}
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            with open(f"/proc/{entry}/stat") as handle:
                # "pid (name) state ppid ...": the name may contain spaces and brackets.
                parent = int(handle.read().rsplit(")", 1)[1].split()[1])
        except (OSError, IndexError, ValueError):
            continue
        children.setdefault(parent, []).append(int(entry))
    tree, queue = [], [pid]
    while queue:
        current = queue.pop()
        tree.append(current)
        queue.extend(children.get(current, []))
    for member in tree:
        try:
            os.kill(member, signal.SIGKILL)
        except ProcessLookupError:
            pass


# The runs of `blood test` that are under way, so that Ctrl-C can stop them all.
RUNNING = set()
RUNNING_LOCK = threading.Lock()


def run_tests(blood, scratch, tests):
    """Runs the tests of `tests` in `scratch`, all of them if it is empty.

    Returns a verdict and the runner's last line. The verdict is None if every test passed.
    """
    files = [f"src/{test}_tests.blood" for test in tests]
    environment = dict(os.environ, BLOOD_NO_VERDICT_CACHE="1")
    run = subprocess.Popen([blood, "test", *files], cwd=scratch, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, env=environment)
    with RUNNING_LOCK:
        RUNNING.add(run.pid)
    try:
        output, _ = run.communicate(timeout=TIME_LIMIT_SECONDS)
    except subprocess.TimeoutExpired:
        stop_with_descendants(run.pid)
        run.communicate()
        return "HUNG", f"no end within {TIME_LIMIT_SECONDS} s"
    finally:
        with RUNNING_LOCK:
            RUNNING.discard(run.pid)
    counts = [line for line in output.splitlines() if "picked=" in line]
    tail = counts[-1].strip() if counts else "no result line"
    if run.returncode == 0:
        return None, tail
    if "case timed out after" in output:
        stopped = sum(1 for line in output.splitlines() if "case timed out after" in line)
        return "HUNG", f"the runner stopped {stopped} test(s) at its time limit; {tail}"
    if " failed=0 " in tail:
        # No test failed: the defect did not compile. It is caught, but by the compiler, and
        # says nothing about the tests.
        return "refused", tail
    return "caught", tail


def check(defect, blood, whole):
    """Plants one defect in a copy of the package and runs the tests there. Returns a verdict
    and a few words on where it came from."""
    name, path, old, new = defect
    with tempfile.TemporaryDirectory(prefix="nfspulse-mutant-") as scratch:
        shutil.copy(os.path.join(HERE, "package.blood"), scratch)
        shutil.copytree(os.path.join(HERE, "src"), os.path.join(scratch, "src"))
        ok = plant(scratch, path, old, new)
        if ok and name in EXTRA:
            ok = plant(scratch, *EXTRA[name])
        if not ok:
            return "NOT PLANTED", "its text is not in the source exactly once"
        own = [] if whole else TESTS_FOR.get(path, [])
        for tests in own + [[]]:
            verdict, tail = run_tests(blood, scratch, tests)
            where = "the tests of " + ", ".join(tests) if tests else "all tests"
            if verdict is not None:
                return verdict, f"{where}: {tail}"
        return "SURVIVED", f"all tests: {tail}"


def main():
    parser = argparse.ArgumentParser(description="Plants one defect at a time and expects the tests to notice.")
    parser.add_argument("files", nargs="*", metavar="NAME", help="only the defects in files whose name contains NAME")
    parser.add_argument("--named", action="append", default=[], metavar="TEXT", help="only the defects whose name contains TEXT")
    parser.add_argument("--jobs", type=int, default=2, metavar="N", help="defects that are tried side by side (default 2)")
    parser.add_argument("--whole", action="store_true", help="run the whole suite for every defect")
    parser.add_argument("--plant-only", action="store_true", help="check that every defect can be planted, and run nothing")
    arguments = parser.parse_args()

    names = [name for name, _, _, _ in DEFECTS]
    twice = sorted({name for name in names if names.count(name) > 1})
    unknown = sorted(set(EXTRA) - set(names))
    if twice or unknown:
        for name in twice:
            print(f"two defects are called: {name}")
        for name in unknown:
            print(f"a second change for a defect that is not in the list: {name}")
        return 2

    chosen = [
        defect for defect in DEFECTS
        if (not arguments.files or any(part in defect[1] for part in arguments.files))
        and (not arguments.named or any(text in defect[0] for text in arguments.named))
    ]

    if arguments.plant_only:
        missing = [defect[0] for defect in chosen if not plants(*defect)]
        for name in missing:
            print(f"NOT PLANTED  {name}")
        print(f"\n{len(chosen) - len(missing)} of {len(chosen)} defects can be planted")
        return 2 if missing else 0

    blood = shutil.which("blood") or os.path.expanduser("~/.blood/bin/blood")
    started = time.monotonic()
    tally = {}
    pool = concurrent.futures.ThreadPoolExecutor(max_workers=max(1, arguments.jobs))
    try:
        futures = [pool.submit(check, defect, blood, arguments.whole) for defect in chosen]
        # In the order of the list, whichever ends first, so that two runs can be compared.
        for defect, future in zip(chosen, futures):
            verdict, tail = future.result()
            of_file = tally.setdefault(defect[1], {})
            of_file[verdict] = of_file.get(verdict, 0) + 1
            print(f"{verdict:9}  {defect[0]}  [{tail}]", flush=True)
    except KeyboardInterrupt:
        pool.shutdown(wait=False, cancel_futures=True)
        with RUNNING_LOCK:
            for pid in list(RUNNING):
                stop_with_descendants(pid)
        return 130
    pool.shutdown()

    verdicts = ["caught", "refused", "SURVIVED", "HUNG", "NOT PLANTED"]
    print(f"\n{'file':<22}" + "".join(f"{verdict.lower():>13}" for verdict in verdicts))
    for path in sorted(tally):
        print(f"{os.path.basename(path):<22}" + "".join(f"{tally[path].get(verdict, 0):>13}" for verdict in verdicts))
    caught, refused, survived, hung, unplanted = (sum(of_file.get(verdict, 0) for of_file in tally.values()) for verdict in verdicts)
    minutes = (time.monotonic() - started) / 60
    print(f"\n{caught} caught by a test, {refused} refused by the compiler, {survived} survived, {hung} hung, {unplanted} not planted ({len(chosen)} defects in {minutes:.0f} min)")
    if unplanted:
        return 2
    return 1 if survived or hung else 0


if __name__ == "__main__":
    sys.exit(main())
