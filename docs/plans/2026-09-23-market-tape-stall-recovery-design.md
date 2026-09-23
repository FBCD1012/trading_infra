# Market Tape Stall Recovery Design

## Problem

The durable market tape currently treats `max_uncommitted_age` as an integrity boundary. A frame that has already been accepted into a per-feed writer is rejected when either queue age before writing or total age after `sync_data()` exceeds one second. A transient filesystem or operating-system scheduling pause can therefore permanently close an otherwise healthy feed even when the batch can still be written and verified in order.

The September 23 live run demonstrated this failure mode. Multiple independent feed writers reported elevated wall-clock commit latency in the same interval while CPU attribution was unavailable. BookTicker crossed the one-second age threshold and failed closed with ten accepted frames not published downstream. The current event only exposes total commit wall time, so it cannot distinguish queue delay, segment rotation, file writes, `sync_data()`, bookkeeping, or thread descheduling.

## Approved Contract

- `max_uncommitted_age` is a latency-health objective, not a data-integrity boundary.
- Crossing it marks a deadline breach and emits diagnostic evidence, but the writer continues committing accepted frames in order.
- Business readers still receive only fully synced frames.
- Actual write, sync, checksum, rotation, disk-budget, channel, or bounded-queue failures remain fail-closed.
- The per-feed 64 MiB byte budget remains the hard backpressure boundary.
- A feed can recover naturally after the writer catches up; a transient latency breach must not require a process restart.

## Design

Each writer batch records a non-overlapping timing chain:

1. oldest accepted-frame age when the batch starts;
2. batch collection time;
3. optional segment rotation time;
4. frame encoding and file-write time;
5. `sync_data()` time;
6. durable cursor and completion bookkeeping time;
7. total wall-clock time and current-thread CPU time.

The health snapshot adds deadline-breach counters and the last/max observed accepted-frame age. The existing `sync_errors` counter is reserved for fatal writer failures rather than latency breaches. A slow-commit event contains the complete phase breakdown, batch size, deadline status, wall time, and thread CPU time. This permits later evidence-based separation of filesystem sync stalls from scheduler suspension.

No frame is released to a reader before `sync_data()` succeeds. A late batch therefore delays freshness but does not create false continuity, reorder data, or expose uncommitted bytes. Existing downstream freshness gates remain responsible for rejecting stale market state while the writer catches up.

## Failure Semantics

- Deadline exceeded: count, trace as degraded evidence, continue and catch up.
- Writer channel wait exceeds the bounded age while the channel is unavailable: retain the existing fail-closed behavior because ownership transfer did not complete within the configured contract.
- Byte budget exhausted: retain fail-closed behavior.
- File write, `sync_data`, rotation, checksum, or protected disk-budget failure: fail the affected feed closed.
- Other feeds remain independent.

## Verification

- A deliberately delayed commit must cross the age objective, remain nonfatal, become durable, and be read in sequence.
- Readers must observe no frame before the delayed sync completes.
- Real I/O/integrity failures must remain fail-closed.
- Health and trace evidence must report the deadline breach without incrementing it as a successful on-time commit.
- Focused Infra tests, workspace formatting/checking, and affected Runtime tests must pass.

