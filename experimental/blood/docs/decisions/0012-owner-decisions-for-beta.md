# 0012. The project owner's decisions for the road to a beta

State: decided by the project owner on 2026-12-31, with the brief "Road to Beta". Decisions
10 to 14 were added the same day with the brief "Phase A1 — Multi-Endpoint Reactor", which
also repeats decisions 6 to 8. Decision 15 is of 2027-01-01.

## Problem

Milestones 0 and 1 ended with questions that were the owner's to answer: how exact the
command line's wording must be, whether the statistics must reproduce the reference's
histogram, how endpoints are to run side by side, whether the foreign-call service may be
used for one socket option, which toolchain, whether real servers may be probed, and how the
program is to be linked. The handoff of those milestones listed them. This record keeps the
answers in one place, and says which earlier records they change.

## Relevant Rust implementation

Each answer refers to a behaviour of the reference that an earlier record describes:
[0001](0001-toolchain.md), [0008](0008-concurrency-model.md),
[0009](0009-tcp-user-timeout.md), [0011](0011-command-line.md), and the statistics section of
[architecture.md](../architecture.md).

## Blood-native alternatives

They are in the earlier records. This record adds none.

## Selected approach

| No. | Decision | Changes |
| --- | --- | --- |
| 1 | Small differences in the wording of command-line errors are acceptable, if the meaning, the validation and the exit status are the same. | Closes the open question of 0011. The three known differences stay. |
| 2 | Rust's `(os error N)` after an operating-system reason is not required. | Notes on standard error keep the reason without the number ([compatibility.md](../compatibility.md)). |
| 3 | Whole-run statistics are kept in bounded memory: a histogram in idiomatic Blood with an accuracy that is documented and equivalent to the reference's. Percentiles over the live window stay exact. | Replaces milestone 1's list of every sample. Phase B2. The limit of 1,000,000 probes goes when this is done. |
| 4 | One reactor for all endpoints is to be evaluated by explicit feasibility tests, and adopted only if endpoints stay independent and measurements stay accurate. | 0008 stays proposed until phase A1 has measured it at 1, 8, 32 and 100 endpoints. |
| 5 | `TCP_USER_TIMEOUT` is to be set through Blood's native interface to the operating system where possible. A narrowly scoped foreign-call permission is acceptable and must be documented. | 0009's approach is approved. Phase A2 implements it and documents the permission. |
| 6 | Blood stays at 0.0.28 unless a demonstrated blocker needs a newer release. An upgrade is isolated, justified and followed by the whole regression suite. | Confirms 0001. |
| 7 | Validation against real NFS servers is part of the beta plan. The owner names the lab endpoints and authorizes the probing first. | Phase D3. Nothing is sent to a real server before that. |
| 8 | Dynamic linking against glibc is acceptable for the experimental beta. A static musl build is wanted and does not block the beta. | Risk R5 is accepted with that limitation. |
| 9 | Blood's own packages, effects, ownership, testing and concurrency are used where they bring a real benefit. No major part of the application is written in another language. | Confirms the direction of 0003 to 0005. |
| 10 | The first beta targets Rocky Linux 9, Ubuntu 22.04 and Ubuntu 24.04 on x86-64. Rocky Linux 8 is not required for it. | Phase D4. The oldest glibc the beta must run with is Rocky Linux 9's, 2.34. Risk R4 (a nanosecond wait needs Linux 5.11) meets all three: their kernels are 5.14, 5.15 and 6.8. |
| 11 | Validation against real NFS servers comes after GETATTR is implemented, against lab endpoints that the owner provides. | Sharpens decision 7: phase D3 follows phase B1. |
| 12 | The finished beta is for demonstrations inside VAST and for showing to the Blood community. | Phase D5. It sets who the documents and the demonstration are written for. |
| 13 | Publication needs a separate approval. | Confirms the rule of the first brief: no release, no merge into `main`, no submission to Bloodfolio without it. |
| 14 | Phase A0 is accepted for progression to phase A1, with four follow-ups from the independent review: the accounting after a failed write, the ledger's size limit for the reactor, the life of XIDs across reconnection, and the rules for deadlines and receive times. | [0008](0008-concurrency-model.md), [0014](0014-resource-policy.md), [validation-a1.md](../validation-a1.md). |
| 15 | Phase B1 and the phases after it follow without waiting for the independent review, so that there is a demonstration that works and does as much as possible. Each phase is still committed, pushed and reported. | Lifts the rule of the brief "Road to Beta" that every phase is reviewed before the next begins. It changes nothing about decisions 7, 11 and 13: real servers, and anything that is published, still need the owner's word. |
| 16 | One NFS server in the owner's lab, and one export of it, may be probed (2027-01-01). Their names are not in this repository, which is public. | Opens decisions 7 and 11 for that server and that export, and for nothing else. Probes at the default interval or slower, no mount, no write, no failure brought about on purpose. |
| 17 | There is no machine with more than two processors for this work (2027-01-01). | The performance qualification of [0019](0019-performance-verdict.md) cannot be made and stays pending. Its criteria are not relaxed for that, and no claim about performance is made. What the beta says about it is the owner's to decide in phase D2. |

## Reasoning

The owner's. Where the brief gives a reason it is in the decision itself: a condition for
the wording (1), for the reactor (4), for the foreign-call permission (5), for an upgrade (6)
and for real servers (7).

## Tradeoffs

- 1 and 2: a script that matched the reference's error text word for word would not match
  this program's. The exit status and the meaning are the same.
- 3: percentiles of a whole run are exact to the histogram's resolution and no further, as
  they are in the reference.
- 15: a finding of the review can mean that later work has to be done again. The owner was told
  so and chose it.
- 8: the beta needs a glibc at least as new as the one it was built against.

## Evidence

The brief "Road to Beta", section "Resolved architectural decisions", and the brief "Phase
A1 — Multi-Endpoint Reactor", sections "Authorization" and "Updated owner decisions". The
briefs are the owner's and are not in the repository. Decision 15 is the owner's answer to the
question what to build next for a demonstration.

## Known limitations

None of these decisions is implemented by this record. Each names the phase that does it.

## Conditions to revisit

Each decision is the owner's to change. Decision 4 is revisited by design at the end of
phase A1: [0008](0008-concurrency-model.md) now has the tests and measurements, and the
performance part of it stays provisional until a run on a machine that does nothing else.
Decision 6 is revisited whenever a blocker in 0.0.28 is demonstrated.
