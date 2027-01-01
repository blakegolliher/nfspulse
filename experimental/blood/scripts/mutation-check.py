#!/usr/bin/env python3
"""Checks that the tests can fail: plants one defect at a time and expects `blood test` to notice.

A test suite that passes says little unless it would have failed for wrong code. Each entry
below is one defect: a file, the text to replace, and what to put in its place. For each, the
package is copied to a scratch directory, the defect is planted in the copy, and the tests run
there. The sources in this directory are never changed.

    scripts/mutation-check.py                   # every defect
    scripts/mutation-check.py flights prober    # only the defects in files whose name contains one of these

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
    ("prober: an unsent overdue probe is not late", "src/prober.blood",
     "sent_late: true, outcome: .Lost })", "sent_late: false, outcome: .Lost })"),
    ("prober: late sends are not flagged", "src/prober.blood",
     "    sent_ns.saturating_sub(due_ns) > LATE_SEND_THRESHOLD_NS\n", "    false\n"),
    ("prober: a send is late at the threshold", "src/prober.blood",
     "    sent_ns.saturating_sub(due_ns) > LATE_SEND_THRESHOLD_NS\n", "    sent_ns.saturating_sub(due_ns) >= LATE_SEND_THRESHOLD_NS\n"),
    ("prober: the deadline ignores the timeout", "src/prober.blood",
     "        deadline_ns: sent_ns + timeout_ns,\n", "        deadline_ns: sent_ns + 2 * timeout_ns,\n"),
    ("prober: calls in flight vanish with the connection", "src/prober.blood",
     "                samples.push(lost(flight))\n                continue\n            }\n            .Some(loss)",
     "                continue\n            }\n            .Some(loss)"),
    ("prober: probes after a lost connection vanish", "src/prober.blood",
     "    if loss.is_some() { lose_what_is_left(mut schedule, plan.timeout_ns, mut samples) }\n", ""),
    ("prober: probes after a lost connection are lost at once", "src/prober.blood",
     "        std.sys.Clock.sleep(std.time.Duration { ns: wait_ns.to_i64() })\n", "        let _ = wait_ns\n        schedule.skip_ahead()\n"),
    ("prober: a probe never sent counts as late", "src/prober.blood",
     "            let sent_late = is_too_late_to_send(slot.due_ns, now_ns, timeout_ns)\n", "            let sent_late = true\n"),
    ("prober: without a connection, a probe far behind is not late", "src/prober.blood",
     "            let sent_late = is_too_late_to_send(slot.due_ns, now_ns, timeout_ns)\n", "            let sent_late = false\n"),
    ("prober: the end of the stream is ignored", "src/prober.blood",
     ".Ok(count) => if count == 0 { fail LinkLoss.ServerClosed },", ".Ok(count) => if count == 0 { return },"),
    ("prober: the run ends before the last reply", "src/prober.blood",
     "if schedule.is_finished() && link.flights.open() == 0 { return }", "if schedule.is_finished() { return }"),
    ("prober: the wait ignores the next deadline", "src/prober.blood",
     "let wake_ns = if next_send < next_expiry { next_send } else { next_expiry }", "let wake_ns = if next_send < std.u64.MAX { next_send } else { next_expiry }"),
    ("prober: every call carries the first XID", "src/prober.blood",
     "nfspulse.rpc.encode_call(mut link.request, link.flights.next_xid(), nfspulse.nfs3.NULL, .None, b\"\")",
     "nfspulse.rpc.encode_call(mut link.request, nfspulse.rpc.Xid { raw: 0x4e46_5300 }, nfspulse.nfs3.NULL, .None, b\"\")"),
    ("prober: requests pile up in the buffer", "src/prober.blood",
     "    link.request.clear()\n", ""),
    ("prober: the latency starts after the write", "src/prober.blood",
     "    let sent_ns = std.sys.Clock.now()\n    // One write, so that the request leaves in one segment.\n    let written = try std.sys.Net.send_from(fd, link.request, 0)\n",
     "    let written = try std.sys.Net.send_from(fd, link.request, 0)\n    let sent_ns = std.sys.Clock.now()\n"),
    ("prober: the latency ends before the read", "src/prober.blood",
     "    let received = try link.assembler.receive(fd, READ_MAX)\n    // The latency of every reply completed by this read ends here, before any decoding.\n    let received_ns = std.sys.Clock.now()\n",
     "    let received_ns = std.sys.Clock.now()\n    let received = try link.assembler.receive(fd, READ_MAX)\n"),
    ("prober: each reply gets a clock reading of its own", "src/prober.blood",
     "                outcome: outcome_of(flight, reply.verdict, received_ns),\n",
     "                outcome: outcome_of(flight, reply.verdict, std.sys.Clock.now()),\n"),
    ("prober: a late refusal is an error reply", "src/prober.blood",
     "    if received_ns > flight.deadline_ns { return .Lost }\n    match verdict {\n        .Refused { why } => .ErrorReply { why: .Rejected { why } },\n",
     "    if verdict is .Refused { why } { return .ErrorReply { why: .Rejected { why } } }\n    if received_ns > flight.deadline_ns { return .Lost }\n    match verdict {\n        .Refused { why } => .ErrorReply { why: .Rejected { why } },\n"),
    ("prober: part of a call is taken for the whole", "src/prober.blood",
     ".Ok(count) => if count == link.request.len() { .None } else { .Some(LinkLoss.SendBufferFull) },",
     ".Ok(count) => if count > 0 { .None } else { .Some(LinkLoss.SendBufferFull) },"),
    ("prober: a full send buffer is reported as a failed write", "src/prober.blood",
     ".Err(cause) => if cause.kind is .WouldBlock { .Some(LinkLoss.SendBufferFull) } else { .Some(LinkLoss.CannotSend { cause }) },",
     ".Err(cause) => .Some(LinkLoss.CannotSend { cause }),"),
    ("prober: a failed write is reported as a full send buffer", "src/prober.blood",
     ".Err(cause) => if cause.kind is .WouldBlock { .Some(LinkLoss.SendBufferFull) } else { .Some(LinkLoss.CannotSend { cause }) },",
     ".Err(cause) => { let _ = cause; .Some(LinkLoss.SendBufferFull) },"),
    ("prober: the probe of a failed write vanishes", "src/prober.blood",
     "        samples.push(Sample { slot: slot.number, scheduled_ns: slot.offset_ns, sent_late, outcome: .Lost })\n        fail loss\n",
     "        fail loss\n"),
    ("prober: the probe of a failed write is never late", "src/prober.blood",
     "        samples.push(Sample { slot: slot.number, scheduled_ns: slot.offset_ns, sent_late, outcome: .Lost })\n        fail loss\n",
     "        samples.push(Sample { slot: slot.number, scheduled_ns: slot.offset_ns, sent_late: false, outcome: .Lost })\n        fail loss\n"),
    ("prober: a failed write does not end the connection", "src/prober.blood",
     "        samples.push(Sample { slot: slot.number, scheduled_ns: slot.offset_ns, sent_late, outcome: .Lost })\n        fail loss\n",
     "        samples.push(Sample { slot: slot.number, scheduled_ns: slot.offset_ns, sent_late, outcome: .Lost })\n        let _ = loss\n        return\n"),
    ("prober: overdue calls are given up before the due probes are sent", "src/prober.blood",
     "        send_due_probes(fd, mut schedule, timeout_ns, mut link, mut samples)?\n        expire_overdue_probes(mut link, mut samples)\n",
     "        expire_overdue_probes(mut link, mut samples)\n        send_due_probes(fd, mut schedule, timeout_ns, mut link, mut samples)?\n        expire_overdue_probes(mut link, mut samples)\n"),

    # --- summary.blood ---
    ("summary: a late send counted only when the probe was answered", "src/summary.blood",
     "        if sample.sent_late { tally.late_sends += 1 }\n        match sample.outcome {\n            .Answered { latency_ns } => tally.latencies.push(latency_ns),",
     "        match sample.outcome {\n            .Answered { latency_ns } => {\n                if sample.sent_late { tally.late_sends += 1 }\n                tally.latencies.push(latency_ns)\n            },"),
    ("summary: an error reply counted as lost", "src/summary.blood",
     "            .ErrorReply { .. } => tally.error_replies += 1,", "            .ErrorReply { .. } => tally.lost += 1,"),
    ("summary: latencies not sorted", "src/summary.blood",
     "    tally.latencies.sort()\n", ""),
    ("summary: percentile rank rounds down", "src/summary.blood",
     "let rank = (count * per_mille + 999) / 1000", "let rank = (count * per_mille) / 1000"),
    ("summary: percentile rank one too high", "src/summary.blood",
     "    .Some(t.latencies[if rank == 0 { 0 } else { rank - 1 }])", "    .Some(t.latencies[if rank >= count { count - 1 } else { rank }])"),
    ("summary: microseconds rounded down", "src/summary.blood",
     "let microseconds = (ns + 500) / 1000", "let microseconds = ns / 1000"),
    ("summary: thousandths without leading zeros", "src/summary.blood",
     'let zeros = if thousandths < 10 { "00" } else if thousandths < 100 { "0" } else { "" }', 'let zeros = ""'),

    # --- headless.blood ---
    ("headless: --json not refused", "src/headless.blood",
     "    if options.json { fail NotYet.Json }\n", ""),
    ("headless: --reserved-port not refused", "src/headless.blood",
     "    if options.reserved_port { fail NotYet.ReservedPort }\n", ""),
    ("headless: --export not refused", "src/headless.blood",
     "    if options.export.is_some() { fail NotYet.Export }\n", ""),
    ("headless: several targets not refused", "src/headless.blood",
     "    if options.targets.len() != 1 { fail NotYet.SeveralTargets { count: options.targets.len() } }\n", ""),
    ("headless: count limit off by one", "src/headless.blood",
     "    if count > MAX_COUNT { fail", "    if count >= MAX_COUNT { fail"),
    ("headless: several addresses not refused", "src/headless.blood",
     "    if addresses.len() > 1 { fail", "    if addresses.len() > 9 { fail"),
    ("headless: the label of a name lacks its address", "src/headless.blood",
     'Endpoint { label: "$target (${addresses[0].text()})", address', 'Endpoint { label: target.clone(), address'),
    ("headless: the run starts at once", "src/headless.blood",
     "start_ns: std.sys.Clock.now() + START_DELAY_NS,", "start_ns: std.sys.Clock.now(),"),
    ("headless: the timeout in microseconds", "src/headless.blood",
     "let timeout_ns = request.timeout_ms * 1_000_000", "let timeout_ns = request.timeout_ms * 1_000"),
    ("headless: the interval in microseconds", "src/headless.blood",
     "interval_ns: request.interval_ms * 1_000_000,", "interval_ns: request.interval_ms * 1_000,"),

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
    blood = shutil.which("blood") or os.path.expanduser("~/.blood/bin/blood")
    caught = refused = survived = hung = unplanted = 0
    for name, path, old, new in DEFECTS:
        if only and not any(name in path for name in only):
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
