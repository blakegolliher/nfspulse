#!/usr/bin/env python3
"""Checks that the tests can fail: plants one defect at a time and expects `blood test` to notice.

A test suite that passes says little unless it would have failed for wrong code. Each entry
below is one defect: a file, the text to replace, and what to put in its place. For each, the
package is copied to a scratch directory, the defect is planted in the copy, and the tests run
there. The sources in this directory are never changed.

    scripts/mutation-check.py                   # every defect
    scripts/mutation-check.py flights prober    # only the defects in files whose name contains one of these
    scripts/mutation-check.py --named TEXT      # only the defects whose name contains TEXT; may be given several times

Exit status 0 if every defect was caught, 1 if one survived or hung, 2 if a defect could not be
planted because its text is no longer in the source (then this list needs an update). A defect
that the compiler refuses is counted apart: it is caught, but it says nothing about the tests.

A defect must be caught by a test that fails, not by a clock that runs out. A run that does not
end within the time limit, or in which the test runner had to stop a test after its own limit
of 30 seconds, gets the verdict HUNG and fails the check. On the simulated clock a wrong loop
can wait for ever at one instant; the watchdog of src/watch_tests.blood turns that into a test
failure within seconds, and HUNG says that some loop got past it.
"""

import os
import shutil
import signal
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TIME_LIMIT_SECONDS = 120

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
     "a.record.push_bytes(a.unparsed.view_range(RECORD_MARK_SIZE, fragment_end))", "a.record.push_bytes(a.unparsed.view_range(0, fragment_end))"),

    # --- nfs3.blood ---
    ("nfs3: NULL is procedure 1", "src/nfs3.blood",
     "priv const PROCEDURE_NULL: u32 = 0", "priv const PROCEDURE_NULL: u32 = 1"),
    ("nfs3: program 100005", "src/nfs3.blood",
     "priv const PROGRAM: u32 = 100003", "priv const PROGRAM: u32 = 100005"),
    ("nfs3: NULL results not checked", "src/nfs3.blood",
     "    nfspulse.xdr.finish(std.bytes.Reader.new(results)) catch { cause => fail Malformed { cause } }\n", ""),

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

    # --- flights.blood ---
    ('flights: skipping an XID does nothing', 'src/flights.blood',
     '    requires f.count == 0\n{\n    f.oldest_xid = f.oldest_xid.wrapping_add(1)\n}',
     '    requires f.count == 0\n{\n    f.oldest_xid = f.oldest_xid.wrapping_add(0)\n}'),
    ('flights: the ring never shrinks', 'src/flights.blood',
     'if f.count == 0 && f.seats.len() > INITIAL_SEATS {',
     'if f.count == 0 && f.seats.len() > INITIAL_SEATS * 1_000_000 {'),
    ('flights: the ring shrinks while calls are in it', 'src/flights.blood',
     'if f.count == 0 && f.seats.len() > INITIAL_SEATS {',
     'if f.count <= 1 && f.seats.len() > INITIAL_SEATS {'),
    ('flights: the most in use is not kept', 'src/flights.blood',
     '    if f.count > f.peak { f.peak = f.count }\n',
     '    f.peak = f.count\n'),
    ('flights: the seats for a number of calls are one doubling short', 'src/flights.blood',
     '    while seats < calls { seats = seats * 2 }\n',
     '    while seats * 2 < calls { seats = seats * 2 }\n'),
    ("flights: replies matched by order, not by XID", "src/flights.blood",
     "    let age = xid.raw.wrapping_sub(f.oldest_xid).to_u64()\n", "    let age = 0u64\n"),
    ("flights: an answered call can be answered again", "src/flights.blood",
     "    if !f.seats[at].open { return .None }\n", ""),
    ("flights: a call is overdue one nanosecond late", "src/flights.blood",
     "if now_ns < flight.deadline_ns { return .None }", "if now_ns <= flight.deadline_ns { return .None }"),
    ("flights: overdue calls never leave", "src/flights.blood",
     "    if now_ns < flight.deadline_ns { return .None }\n    f.take_oldest()\n", "    .None\n"),
    ("flights: growing forgets the order", "src/flights.blood",
     "let from = (f.head + index) & (old_length - 1)", "let from = index & (old_length - 1)"),
    ("flights: XID of the oldest does not advance", "src/flights.blood",
     "        f.oldest_xid = f.oldest_xid.wrapping_add(1)\n", ""),
    ("flights: the ring grows a call too late", "src/flights.blood",
     "    if f.count == f.seats.len() { f.grow() }\n", "    if f.count > f.seats.len() { f.grow() }\n"),
    ("flights: the ring grows on every call", "src/flights.blood",
     "    if f.count == f.seats.len() { f.grow() }\n", "    if f.count + 1 >= f.seats.len() / 2 { f.grow() }\n"),
    ("flights: answered seats are never given back", "src/flights.blood",
     "    f.open_count -= 1\n    f.give_back_seats()\n    .Some(flight)\n}\n\n/// The oldest open call",
     "    f.open_count -= 1\n    .Some(flight)\n}\n\n/// The oldest open call"),

    # --- prober.blood ---
    ("prober: a late reply counts", "src/prober.blood",
     "    if received_ns > flight.deadline_ns { return .Lost }\n", ""),
    ("prober: a reply at the deadline is lost", "src/prober.blood",
     "if received_ns > flight.deadline_ns { return .Lost }", "if received_ns >= flight.deadline_ns { return .Lost }"),
    ("prober: latency from the scheduled time, not the write", "src/prober.blood",
     ".Ok(_) => .Answered { latency_ns: received_ns - flight.sent_ns },",
     ".Ok(_) => .Answered { latency_ns: received_ns - flight.scheduled_ns },"),
    ("prober: a refusal counts as an answer", "src/prober.blood",
     ".Refused { why } => .ErrorReply { why: .Rejected { why } },",
     ".Refused { why } => .Answered { latency_ns: received_ns - flight.sent_ns },"),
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
    ("prober: probes after a lost connection are lost at once", "src/prober.blood",
     "        std.sys.Clock.sleep(std.time.Duration { ns: wait_ns.to_i64() })\n", "        let _ = wait_ns\n        schedule.skip_ahead()\n"),
    ("prober: a late refusal is an error reply", "src/prober.blood",
     "    if received_ns > flight.deadline_ns { return .Lost }\n    match verdict {\n        .Refused { why } => .ErrorReply { why: .Rejected { why } },\n",
     "    if verdict is .Refused { why } { return .ErrorReply { why: .Rejected { why } } }\n    if received_ns > flight.deadline_ns { return .Lost }\n    match verdict {\n        .Refused { why } => .ErrorReply { why: .Rejected { why } },\n"),

    # --- endpoint.blood ---
    ('endpoint: an overdue probe that is not sent is not late', 'src/endpoint.blood',
     'e.report(slot, true, .Lost, mut out)',
     'e.report(slot, false, .Lost, mut out)'),
    ('endpoint: a probe without a connection counts as late', 'src/endpoint.blood',
     '        } else {\n            e.report(slot, false, .Lost, mut out)\n        }',
     '        } else {\n            e.report(slot, true, .Lost, mut out)\n        }'),
    ('endpoint: without a connection, a probe far behind is not late', 'src/endpoint.blood',
     '} else if nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {',
     '} else if e.state() == .Up && nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {'),
    ('endpoint: overdue probes are always sent', 'src/endpoint.blood',
     '} else if nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {',
     '} else if e.state() != .Up && nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns) {'),
    ('endpoint: slots that came due during an attempt to connect are judged by their age', 'src/endpoint.blood',
     'if slot.due_ns <= e.spared_until_ns {',
     'if slot.due_ns <= 0 {'),
    ('endpoint: an attempt in progress spares nothing', 'src/endpoint.blood',
     '    if e.state() == .Connecting { e.spared_until_ns = now_ns }\n',
     ''),
    ('endpoint: a new connection spares nothing', 'src/endpoint.blood',
     '    e.spared_until_ns = std.sys.Clock.now()\n    e.counters.connections += 1\n',
     '    e.counters.connections += 1\n'),
    ('endpoint: a failed attempt spares nothing', 'src/endpoint.blood',
     '    e.spared_until_ns = std.sys.Clock.now()\n    e.counters.failed_attempts += 1\n',
     '    e.counters.failed_attempts += 1\n'),
    ('endpoint: each slot of a batch gets a clock reading of its own', 'src/endpoint.blood',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, now_ns, e.timeout_ns)',
     'nfspulse.prober.is_too_late_to_send(slot.due_ns, std.sys.Clock.now(), e.timeout_ns)'),
    ('endpoint: a batch that goes on in the next turn takes a new clock reading', 'src/endpoint.blood',
     'if next.due_ns <= now_ns { e.batch_ns = .Some(now_ns) }',
     'if next.due_ns <= now_ns { e.batch_ns = .Some(std.sys.Clock.now()) }'),
    ('endpoint: a batch goes on when nothing more is due', 'src/endpoint.blood',
     'if next.due_ns <= now_ns { e.batch_ns = .Some(now_ns) }',
     'if next.due_ns > now_ns { e.batch_ns = .Some(now_ns) }'),
    ('endpoint: no limit on the writes of a turn', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN || taken == SLOTS_PER_TURN {',
     'if taken == SLOTS_PER_TURN {'),
    ('endpoint: no limit on the slots of a turn', 'src/endpoint.blood',
     'if sends == SENDS_PER_TURN || taken == SLOTS_PER_TURN {',
     'if sends == SENDS_PER_TURN {'),
    ('endpoint: the XID of a write that failed is used again', 'src/endpoint.blood',
     '            e.flights.skip_xid()\n',
     ''),
    ('endpoint: requests pile up in the buffer', 'src/endpoint.blood',
     '    e.request.clear()\n',
     ''),
    ('endpoint: the latency starts after the write', 'src/endpoint.blood',
     '    let sent_ns = std.sys.Clock.now()\n    // One write, so that the request leaves in one segment.\n    let written = try std.sys.Net.send_from(fd, e.request, 0)\n',
     '    let written = try std.sys.Net.send_from(fd, e.request, 0)\n    let sent_ns = std.sys.Clock.now()\n'),
    ('endpoint: the latency ends before the read', 'src/endpoint.blood',
     '    let received = try e.assembler.receive(fd, READ_MAX)\n    // The latency of every reply completed by this read ends here, before any decoding.\n    let received_ns = std.sys.Clock.now()\n',
     '    let received_ns = std.sys.Clock.now()\n    let received = try e.assembler.receive(fd, READ_MAX)\n'),
    ('endpoint: replies are timed when they are decoded, not when they were read', 'src/endpoint.blood',
     'try e.handle_records(received_ns, mut out)',
     'try e.handle_records(received_ns + (std.sys.Clock.now() - received_ns), mut out)'),
    ('endpoint: part of a call is taken for the whole', 'src/endpoint.blood',
     '.Ok(count) => if count == e.request.len() { .None }',
     '.Ok(count) => if count > 0 { .None }'),
    ('endpoint: a full send buffer is reported as a failed write', 'src/endpoint.blood',
     '=> if cause.kind is .WouldBlock {',
     '=> if cause.kind is .BrokenPipe {'),
    ('endpoint: the probe of a failed write vanishes', 'src/endpoint.blood',
     '        .Some(loss) => {\n            e.report(slot, sent_late, .Lost, mut out)\n',
     '        .Some(loss) => {\n'),
    ('endpoint: the probe of a failed write is never late', 'src/endpoint.blood',
     'e.report(slot, sent_late, .Lost, mut out)',
     'e.report(slot, false, .Lost, mut out)'),
    ('endpoint: a failed write does not end the connection', 'src/endpoint.blood',
     '            e.lose_link(mut poller, move loss, mut out)\n            // The server may have the request, or a part of it. Its XID is used up.\n            e.flights.skip_xid()\n',
     '            let _ = loss\n'),
    ('endpoint: the deadline ignores the timeout', 'src/endpoint.blood',
     'deadline_ns: sent_ns + e.timeout_ns,',
     'deadline_ns: sent_ns,'),
    ('endpoint: late sends are not noted on the call', 'src/endpoint.blood',
     '                deadline_ns: sent_ns + e.timeout_ns,\n                sent_late,\n',
     '                deadline_ns: sent_ns + e.timeout_ns,\n                sent_late: false,\n'),
    ('endpoint: calls in flight vanish with the connection', 'src/endpoint.blood',
     '        let .Some(flight) = e.flights.take_oldest() else { break }\n        out.push(Event { endpoint: e.index, what: .Probe { sample: lost(flight) } })\n',
     '        let .Some(_) = e.flights.take_oldest() else { break }\n'),
    ('endpoint: overdue calls vanish', 'src/endpoint.blood',
     '        let .Some(flight) = e.flights.take_overdue(now_ns) else { break }\n        out.push(Event { endpoint: e.index, what: .Probe { sample: lost(flight) } })\n',
     '        let .Some(_) = e.flights.take_overdue(now_ns) else { break }\n'),
    ('endpoint: the end of the stream is ignored', 'src/endpoint.blood',
     '            if count == 0 {\n                e.lose_link(mut poller, nfspulse.prober.LinkLoss.ServerClosed, mut out)\n                return\n            }\n',
     ''),
    ('endpoint: a read that fails is ignored', 'src/endpoint.blood',
     '.Err(cause) => if !(cause.kind is .WouldBlock || cause.is_interrupted()) {',
     '.Err(cause) => if cause.kind is .WouldBlock && cause.is_interrupted() {'),
    ('endpoint: a read that finds nothing after all ends the connection', 'src/endpoint.blood',
     '.Err(cause) => if !(cause.kind is .WouldBlock || cause.is_interrupted()) {',
     '.Err(cause) => if !cause.is_interrupted() {'),
    ('endpoint: an interrupted read ends the connection', 'src/endpoint.blood',
     '.Err(cause) => if !(cause.kind is .WouldBlock || cause.is_interrupted()) {',
     '.Err(cause) => if !(cause.kind is .WouldBlock) {'),
    ('endpoint: what is left of a record goes to the next connection', 'src/endpoint.blood',
     '    e.swap_link(mut poller, .Up { fd: move fd })\n    e.assembler.reset()\n',
     '    e.swap_link(mut poller, .Up { fd: move fd })\n'),
    ('endpoint: an event for the connection before is taken for this one', 'src/endpoint.blood',
     '    if generation != e.generation { return false }\n',
     ''),
    ('endpoint: the connection number stays when a socket is closed', 'src/endpoint.blood',
     '    e.generation = e.generation.wrapping_add(1)\n',
     ''),
    ('endpoint: the token leaves out the connection number', 'src/endpoint.blood',
     'std.sys.Token { raw: (index << 32) | generation.to_u64() }',
     'std.sys.Token { raw: (index << 32) | (generation.to_u64() & 0) }'),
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
    ('endpoint: an attempt to connect is never given up', 'src/endpoint.blood',
     'let give_up_ns = std.sys.Clock.now() + e.timeout_ns',
     'let give_up_ns = std.u64.MAX - 1'),
    ('endpoint: an attempt to connect is given up at once', 'src/endpoint.blood',
     'let give_up_ns = std.sys.Clock.now() + e.timeout_ns',
     'let give_up_ns = std.sys.Clock.now()'),
    ('endpoint: the wait ignores the next deadline', 'src/endpoint.blood',
     '        if deadline_ns < wake_ns { wake_ns = deadline_ns }\n',
     '        if deadline_ns < wake_ns { wake_ns = wake_ns }\n'),
    ('endpoint: the wait ignores the next slot', 'src/endpoint.blood',
     'if e.schedule.next_slot() is .Some(slot) { wake_ns = slot.due_ns }',
     'if e.schedule.next_slot() is .Some(slot) { wake_ns = slot.due_ns + slot.due_ns / slot.due_ns }'),
    ('endpoint: the wait ignores the next attempt to connect', 'src/endpoint.blood',
     '        .Dial { at_ns } => if at_ns < wake_ns { wake_ns = at_ns },\n',
     '        .Dial { at_ns } => if at_ns < wake_ns { wake_ns = wake_ns },\n'),
    ('endpoint: the wait ignores the end of an attempt to connect', 'src/endpoint.blood',
     '        .GiveUp { at_ns } => if at_ns < wake_ns { wake_ns = at_ns },\n',
     '        .GiveUp { at_ns } => if at_ns < wake_ns { wake_ns = wake_ns },\n'),
    ('endpoint: finished while calls are in flight', 'src/endpoint.blood',
     'e.begun && e.schedule.is_finished() && e.flights.open() == 0',
     'e.begun && e.schedule.is_finished()'),
    ("endpoint: the poller's failure leaves the connection up", 'src/endpoint.blood',
     '    e.lose_link(mut poller, nfspulse.prober.LinkLoss.CannotWait { cause: cause.clone() }, mut out)\n',
     '    let _ = cause\n'),
    ('endpoint: a retired endpoint keeps its socket', 'src/endpoint.blood',
     '    e.swap_link(mut poller, .Down)\n    e.retry_ns = .None\n    e.address = .None\n    e.retired = true\n',
     '    e.retry_ns = .None\n    e.address = .None\n    e.retired = true\n'),

    # --- reactor.blood ---
    ('reactor: every turn starts with the first endpoint', 'src/reactor.blood',
     'let first = r.stats.turns % count',
     'let first = r.stats.turns % count * 0'),
    ('reactor: the last endpoint is never worked', 'src/reactor.blood',
     '    for step in 0..count {\n        let at = (first + step) % count\n',
     '    for step in 0..count - 1 {\n        let at = (first + step) % count\n'),
    ('reactor: calls are not given up', 'src/reactor.blood',
     '        r.endpoints[at].expire(mut out)\n',
     ''),
    ('reactor: attempts to connect are not tended', 'src/reactor.blood',
     '        r.endpoints[at].tend(mut r.poller, mut out)\n',
     ''),
    ('reactor: overdue calls are given up before the due probes are sent', 'src/reactor.blood',
     '        r.endpoints[at].send_due(mut r.poller, mut out)\n        r.endpoints[at].expire(mut out)\n',
     '        r.endpoints[at].expire(mut out)\n        r.endpoints[at].send_due(mut r.poller, mut out)\n'),
    ('reactor: the wait is for the latest endpoint, not the earliest', 'src/reactor.blood',
     '            if at_ns < wake_ns { wake_ns = at_ns }\n        }\n    }\n',
     '            if at_ns > wake_ns || wake_ns == std.u64.MAX { wake_ns = at_ns }\n        }\n    }\n'),
    ('reactor: a finished endpoint is not retired', 'src/reactor.blood',
     '            r.endpoints[at].retire(mut r.poller)\n            continue\n',
     '            continue\n'),
    # Not planted: "replies are decoded before the other sockets are read". The reactor reads
    # every ready socket before it decodes anything, so that no reply waits to be read, and so
    # to be timed, while another endpoint's replies are decoded. Decoding takes no time on the
    # simulated clock, so the two orders give the same samples there, and no test can tell
    # them apart. What the order is worth shows in scripts/measure-reactor.py, not here.
    ('reactor: what was read is not decoded in the same turn', 'src/reactor.blood',
     '        if at < count { r.endpoints[at].digest(mut r.poller, mut out) }\n',
     '        if at + 1 < count { r.endpoints[at].digest(mut r.poller, mut out) }\n'),
    ('reactor: an event for no endpoint is not checked', 'src/reactor.blood',
     '        let fresh = at < count && r.endpoints[at].ready(',
     '        let fresh = at <= count && r.endpoints[at].ready('),
    ('reactor: only the first event of a wait is handled', 'src/reactor.blood',
     '    for position in 0..reported {\n        let token = r.ready[position].token\n',
     '    for position in 0..1 {\n        let token = r.ready[position].token\n'),
    ("reactor: the poller's failure is ignored", 'src/reactor.blood',
     '            r.go_blind(cause, mut out)\n            return\n',
     '            let _ = cause\n            return\n'),
    ('reactor: without a poller it does not sleep', 'src/reactor.blood',
     '        std.sys.Clock.sleep(std.time.Duration { ns: remaining_ns.to_i64() })\n        return\n',
     '        return\n'),
    ('reactor: connecting before the run does not wait for slow servers', 'src/reactor.blood',
     '        if !r.is_connecting() { break }\n        r.turn(mut out)\n',
     '        if !r.is_connecting() { break }\n        break\n'),
    ('reactor: the wait ends a millisecond late', 'src/reactor.blood',
     'let remaining_ns = wake_ns.saturating_sub(std.sys.Clock.now())',
     'let remaining_ns = wake_ns.saturating_sub(std.sys.Clock.now()) + 1_000_000'),

    # --- capacity.blood ---
    ("capacity: the limit is one timeout's calls", 'src/capacity.blood',
     '3 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     'timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN'),
    ('capacity: the limit forgets the writes of a turn', 'src/capacity.blood',
     '3 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '3 * timetables * (timeout_ns / interval_ns + 1)'),
    ('capacity: the limit forgets the second timetable', 'src/capacity.blood',
     '3 * timetables * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN',
     '3 * (timeout_ns / interval_ns + 1) + nfspulse.endpoint.SENDS_PER_TURN'),
    ('capacity: the need is of one endpoint', 'src/capacity.blood',
     'bytes: endpoints * bytes_each }',
     'bytes: bytes_each }'),
    ('capacity: the need counts calls, not seats', 'src/capacity.blood',
     'let bytes_each = seats * nfspulse.flights.seat_bytes()',
     'let bytes_each = calls * nfspulse.flights.seat_bytes()'),
    ('capacity: the budget is passed at its own figure', 'src/capacity.blood',
     'n.bytes <= LEDGER_BUDGET_BYTES',
     'n.bytes < LEDGER_BUDGET_BYTES'),
    ('capacity: one endpoint too many fits', 'src/capacity.blood',
     'LEDGER_BUDGET_BYTES / n.bytes_each',
     'LEDGER_BUDGET_BYTES / n.bytes_each + 1'),

    # --- summary.blood ---
    ('summary: a late send counted only when the probe was answered', 'src/summary.blood',
     '    if sample.sent_late { c.late_sends += 1 }\n    match sample.outcome {\n        .Answered { latency_ns } => c.latencies.push(latency_ns),',
     '    match sample.outcome {\n        .Answered { latency_ns } => {\n            if sample.sent_late { c.late_sends += 1 }\n            c.latencies.push(latency_ns)\n        },'),
    ('summary: an error reply counted as lost', 'src/summary.blood',
     '        .ErrorReply { .. } => c.error_replies += 1,',
     '        .ErrorReply { .. } => c.lost += 1,'),
    ('summary: latencies not sorted', 'src/summary.blood',
     '    latencies.sort()\n',
     ''),
    ('summary: probes counted only when answered', 'src/summary.blood',
     '    c.probes += 1\n    if sample.sent_late',
     '    if sample.outcome is .Answered { .. } { c.probes += 1 }\n    if sample.sent_late'),
    ("summary: percentile rank rounds down", "src/summary.blood",
     "let rank = (count * per_mille + 999) / 1000", "let rank = (count * per_mille) / 1000"),
    ("summary: percentile rank one too high", "src/summary.blood",
     "    .Some(t.latencies[if rank == 0 { 0 } else { rank - 1 }])", "    .Some(t.latencies[if rank >= count { count - 1 } else { rank }])"),
    ("summary: microseconds rounded down", "src/summary.blood",
     "let microseconds = (ns + 500) / 1000", "let microseconds = ns / 1000"),
    ("summary: thousandths without leading zeros", "src/summary.blood",
     'let zeros = if thousandths < 10 { "00" } else if thousandths < 100 { "0" } else { "" }', 'let zeros = ""'),

    # --- headless.blood ---
    ('headless: a run without --count not refused', 'src/headless.blood',
     'let .Some(count) = options.count else { fail NotYet.TerminalUi }',
     'let count = options.count ?? 1'),
    ('headless: the limit on probes is for one endpoint', 'src/headless.blood',
     'if request.count > MAX_PROBES / endpoints {',
     'if request.count > MAX_PROBES {'),
    ('headless: the limit on probes is off by one', 'src/headless.blood',
     'if request.count > MAX_PROBES / endpoints {',
     'if request.count >= MAX_PROBES / endpoints {'),
    ('headless: the limit on memory is not applied', 'src/headless.blood',
     '    if !need.fits() { fail',
     '    if !need.fits() && endpoints == 0 { fail'),
    ('headless: the limit on memory takes the timeout for the interval', 'src/headless.blood',
     'nfspulse.capacity.Need.of(endpoints, request.interval_ms * 1_000_000, request.timeout_ms * 1_000_000, 1)',
     'nfspulse.capacity.Need.of(endpoints, request.timeout_ms * 1_000_000, request.interval_ms * 1_000_000, 1)'),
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
    ('headless: the run starts at once', 'src/headless.blood',
     'let start_ns = std.sys.Clock.now() + START_DELAY_NS',
     'let start_ns = std.sys.Clock.now()'),
    ('headless: the interval in microseconds', 'src/headless.blood',
     '    let interval_ns = request.interval_ms * 1_000_000\n',
     '    let interval_ns = request.interval_ms * 1_000\n'),
    ('headless: the endpoints are not staggered', 'src/headless.blood',
     'first_offset_ns: nfspulse.schedule.stagger(position, endpoints.len(), interval_ns),',
     'first_offset_ns: nfspulse.schedule.stagger(0, endpoints.len(), interval_ns),'),
    ('headless: a sentence is printed every time', 'src/headless.blood',
     '            if repeated { continue }\n',
     ''),
    ('headless: a sentence is printed once for all endpoints', 'src/headless.blood',
     '            kept[event.endpoint].last_note = .Some(text.clone())\n',
     '            kept[0].last_note = .Some(text.clone())\n'),
    ('headless: samples are counted under the first endpoint', 'src/headless.blood',
     'if event.what is .Probe { sample } { kept[event.endpoint].counting.record(sample) }',
     'if event.what is .Probe { sample } { kept[0].counting.record(sample) }'),
    ('headless: connections made before the run are announced', 'src/headless.blood',
     '.Connected => if running { .Some("connected") } else { .None },',
     '.Connected => .Some("connected"),'),
    ('headless: a refused call is not announced', 'src/headless.blood',
     '            .ErrorReply { why } => .Some(why.message()),',
     '            .ErrorReply { .. } => .None,'),
    ('headless: the events of a turn are kept', 'src/headless.blood',
     '    events.clear()\n}',
     '}'),
    ("headless: --json not refused", "src/headless.blood",
     "    if options.json { fail NotYet.Json }\n", ""),
    ("headless: --reserved-port not refused", "src/headless.blood",
     "    if options.reserved_port { fail NotYet.ReservedPort }\n", ""),
    ("headless: --export not refused", "src/headless.blood",
     "    if options.export.is_some() { fail NotYet.Export }\n", ""),
    ("headless: the timeout in microseconds", "src/headless.blood",
     "let timeout_ns = request.timeout_ms * 1_000_000", "let timeout_ns = request.timeout_ms * 1_000"),

    # --- options.blood ---
    ("options: interval bound one too high", "src/options.blood",
     "priv const MAX_INTERVAL_MS: u64 = 1000", "priv const MAX_INTERVAL_MS: u64 = 1001"),
    ("options: timeout of zero accepted", "src/options.blood",
     "priv const MIN_TIMEOUT_MS: u64 = 1", "priv const MIN_TIMEOUT_MS: u64 = 0"),
    ("options: default port 2048", "src/options.blood",
     'value_name: "PORT", default: "2049"', 'value_name: "PORT", default: "2048"'),
    ("options: default interval of a second", "src/options.blood",
     'value_name: "MS", default: "100"', 'value_name: "MS", default: "1000"'),
]

# The one defect above that needs a helper the product does not have.
EXTRA = {
    "endpoint: what is left of a record goes to the next connection": (
        "src/endpoint.blood",
        "    e.assembler.reset()\n    e.read_ns = .None\n    e.counters.lost_links += 1\n",
        "    e.read_ns = .None\n    e.counters.lost_links += 1\n",
    ),
    "prober: probes after a lost connection are lost at once": (
        "src/schedule.blood",
        "\n/// Whether every slot has been handed out.",
        "\npub fn Schedule.skip_ahead(mut s: Schedule) { s.start_ns = 0 }\n\n/// Whether every slot has been handed out.",
    ),
}


def plant(root, path, old, new):
    full = os.path.join(root, path)
    with open(full, encoding="utf-8") as handle:
        text = handle.read()
    if text.count(old) != 1:
        return False
    with open(full, "w", encoding="utf-8") as handle:
        handle.write(text.replace(old, new))
    return True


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


def main():
    only = sys.argv[1:]
    named = []
    while only[:1] == ["--named"]:
        named.append(only[1])
        only = only[2:]
    blood = shutil.which("blood") or os.path.expanduser("~/.blood/bin/blood")
    caught = refused = survived = hung = unplanted = 0
    for name, path, old, new in DEFECTS:
        if only and not any(part in path for part in only):
            continue
        if named and not any(text in name for text in named):
            continue
        with tempfile.TemporaryDirectory(prefix="nfspulse-mutant-") as scratch:
            shutil.copy(os.path.join(HERE, "package.blood"), scratch)
            shutil.copytree(os.path.join(HERE, "src"), os.path.join(scratch, "src"))
            ok = plant(scratch, path, old, new)
            if ok and name in EXTRA:
                ok = plant(scratch, *EXTRA[name])
            if not ok:
                print(f"NOT PLANTED  {name}")
                unplanted += 1
                continue
            run = subprocess.Popen([blood, "test"], cwd=scratch, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
            try:
                output, _ = run.communicate(timeout=TIME_LIMIT_SECONDS)
                counts = [line for line in output.splitlines() if "picked=" in line]
                tail = counts[-1].strip() if counts else "no result line"
                if run.returncode == 0:
                    verdict = "SURVIVED"
                elif "case timed out after" in output:
                    stopped = sum(1 for line in output.splitlines() if "case timed out after" in line)
                    tail = f"the runner stopped {stopped} test(s) at its time limit; {tail}"
                    verdict = "HUNG"
                elif " failed=0 " in tail:
                    # No test failed: the defect did not compile. It is caught, but by the
                    # compiler, and says nothing about the tests.
                    verdict = "refused"
                else:
                    verdict = "caught"
            except subprocess.TimeoutExpired:
                stop_with_descendants(run.pid)
                run.communicate()
                tail = f"no end within {TIME_LIMIT_SECONDS} s"
                verdict = "HUNG"
            if verdict == "caught":
                caught += 1
            elif verdict == "refused":
                refused += 1
            elif verdict == "HUNG":
                hung += 1
            else:
                survived += 1
            print(f"{verdict:9}  {name}  [{tail}]", flush=True)
    print(f"\n{caught} caught by a test, {refused} refused by the compiler, {survived} survived, {hung} hung, {unplanted} not planted")
    if unplanted:
        return 2
    return 1 if survived or hung else 0


if __name__ == "__main__":
    sys.exit(main())
