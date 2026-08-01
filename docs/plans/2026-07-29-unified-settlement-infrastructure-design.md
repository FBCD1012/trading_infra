# Unified Settlement Infrastructure Design

**Date:** 2026-07-29

## Goal

Promote settlement from duplicated application-owned behavior into a shared
infrastructure layer. Alpha Paper, Research, and fixed-horizon Markout producers
register versioned tasks with one settlement kernel. The kernel consumes ordered
AggTrades once, schedules due work, selects the first valid post-boundary trade,
enforces timeliness, restores pending work, guarantees idempotent resolution, and
records a durable end-to-end trace.

The first migration phase is structure-only. Existing settlement semantics, CSV
paths and schemas, terminal messages, Paper/Research statistics, and Live Alpha
behavior remain unchanged.

## Current Problem

Settlement is currently distributed across multiple application collectors:

- Alpha Paper settlements;
- Alpha Context markouts;
- Microstructure multi-horizon markouts;
- cross-market probability guidance;
- ten-minute pricing samples;
- Polymarket two-leg samples.

Each path independently sorts AggTrades, scans pending work, decides whether a
task is due or late, restores and reconciles pending state, writes outputs, and
reports failures. Shared code currently covers event-contract payoff semantics
and some CSV reconciliation, but not task scheduling, durability, delivery, or
traceability.

This duplication creates inconsistent recovery behavior, repeated work, and a
high cost for adding or auditing a settlement producer.

## Chosen Architecture

Use a generic settlement kernel with business adapters.

The kernel owns infrastructure concerns:

- durable task registration;
- ordered price observation;
- due-time scheduling;
- first-post-boundary price evidence;
- price-path evidence used by MFE and MAE;
- timeliness classification;
- task and result idempotency;
- result delivery and acknowledgement;
- retry and quarantine state;
- health statistics;
- lifecycle tracing;
- shadow reconciliation during migration.

Business adapters own domain concerns:

- constructing a versioned task payload;
- deterministically turning a resolved evidence envelope into the existing
  domain result;
- idempotently writing the existing CSV schema;
- returning an acknowledgement and optional terminal notification.

The settlement kernel belongs in `src/settlement/`, not in `src/app`, `src/alpha`,
or `src/research`.

```text
AggTrade
   |
   v
SettlementKernel
   +-- SQLite WAL: tasks, evidence, results, trace, acknowledgement
   +-- due index and first-post-boundary price selection
   +-- result dispatcher
         +-- Alpha Paper adapter -> existing CSV
         +-- Alpha Context adapter -> existing CSV
         +-- Microstructure adapter -> existing CSV
         +-- XPA adapter -> existing CSV
         +-- Ten-minute Pricing adapter -> existing CSV
         +-- Poly Two-leg adapter -> existing CSV
```

## Module Boundaries

The infrastructure package is divided by responsibility:

```text
src/settlement/
  mod.rs
  model.rs       task, evidence, result envelope, state
  engine.rs      registration, trade ingestion, scheduling, state transitions
  store.rs       SQLite WAL, transactions, migrations, recovery
  trace.rs       lifecycle events and trace queries
  dispatcher.rs  result delivery, retry, and acknowledgement
  health.rs      pending, overdue, retry, quarantine, and unacked metrics
  shadow.rs      old-versus-new reconciliation
```

Adapters should remain close to their owning business modules while implementing
a narrow settlement adapter contract. The application shell constructs the
kernel, routes each AggTrade batch to it once, registers tasks produced by the
business modules, and displays notifications returned after successful delivery.
It does not retain business-specific pending settlement queues.

## Task Model

Every registered task contains:

- `settlement_id`: stable business idempotency key, namespaced by task kind;
- `trace_id`: stable lifecycle identifier retained across restart and retry;
- `kind`: registered adapter kind;
- `target_ts_ms`: target settlement boundary;
- `max_lag_ms`: maximum accepted post-boundary delay;
- `price_protocol`: versioned price-selection protocol;
- `payload_version`: version of the opaque business payload;
- `payload_json`: business context required to create the existing result;
- `adapter_version`: resolver/delivery contract required for the task;
- optional price-path policy, including high/low tracking requirements;
- registration and update timestamps.

Examples of stable keys include `alpha-paper:<signal_id>` and
`microstructure:<sample_id>:<horizon_sec>`.

The kernel treats `payload_json` as opaque. An adapter version must be explicitly
available to resolve a task. Unknown or incompatible versions are quarantined
rather than interpreted using current code.

## State Machine

```text
REGISTERED -> ARMED -> DUE -> RESOLVED -> DELIVERED -> ACKED
                         \-> INVALID_LATE

retryable operation -> RETRYABLE_ERROR
bad or unsupported data -> QUARANTINED
```

Registration and the first trace event are written in one transaction. A unique
constraint on `settlement_id` makes duplicate registration idempotent.

For every valid task, resolution produces at most one durable result row. The
result is persisted before delivery. Delivery is at least once; an adapter must
perform an idempotent output check using `settlement_id`, then acknowledge the
result. If the process crashes after a CSV append but before acknowledgement,
redelivery sees the existing id and acknowledges without appending a duplicate.
This yields effective-once business output while keeping existing CSV sinks.

## Price Evidence And Outcome Flow

The kernel receives a batch of valid AggTrades and sorts it once by event time and
aggregate trade id. It updates price-path evidence for armed tasks, including
high, low, and their timestamps when requested.

When a task becomes due, the kernel locks the first valid trade whose timestamp is
greater than or equal to `target_ts_ms`. The evidence records:

- aggregate trade id;
- trade event timestamp;
- observed price;
- source and price protocol;
- target timestamp;
- actual timestamp;
- lag in milliseconds;
- timeliness decision;
- captured price-path extrema.

If lag exceeds `max_lag_ms`, the task becomes `INVALID_LATE`. The invalid result
still retains its complete evidence and trace and is delivered using the
business-compatible invalid output.

The adapter combines immutable task payload with immutable evidence to construct
a versioned `result_json`. That result is persisted transactionally before any
CSV delivery. Restart and code upgrades redeliver the stored result rather than
reinterpreting an already resolved task.

Microstructure horizons are independent tasks keyed by sample and horizon.
Alpha Event Tape fill and queue simulation is not migrated wholesale because it
is an execution state machine rather than fixed-horizon settlement. Its fixed
markout component may register with the kernel in a later phase.

## Durable Store

The control plane uses an embedded SQLite database in WAL mode. Existing domain
CSV files remain the official compatibility outputs.

The store contains versioned tables for:

- schema migrations;
- settlement tasks;
- price evidence and extrema;
- immutable resolved results;
- delivery attempts and acknowledgements;
- append-only lifecycle trace events;
- shadow comparison results.

The store uses explicit transactions, a bounded busy timeout, foreign-key checks,
and startup schema/integrity validation. A storage failure is surfaced as a
degraded settlement service. The system must not silently accept new tasks into
an in-memory-only fallback.

The storage API is kept behind a trait or narrow repository boundary so another
backend can replace SQLite without changing task producers or adapters.

## End-To-End Trace

Trace is a first-class durable facility. Every task uses one stable `trace_id`
from registration through final acknowledgement.

Trace events cover:

```text
registered
persisted
armed
price_observed
due
resolved or invalid_late
delivery_attempted
delivered
acknowledged
retry_scheduled
quarantined
```

Each event records the prior and next state, timestamp, settlement id, trace id,
adapter and payload versions, relevant trade evidence, retry count, and error or
quarantine reason.

The first phase provides a read-only CLI:

```text
trading_system settlement-trace --id <settlement-id-or-trace-id>
```

The command prints the task summary and ordered lifecycle timeline, including
price source, trade id, target and actual time, lag, timeliness decision, result,
delivery attempts, and acknowledgement.

Daily operational reporting adds counts for pending, overdue, retryable error,
quarantined, and unacknowledged tasks.

## Failure Handling

- SQLite write failure stops new registration and reports a degraded state.
- CSV failure leaves the immutable result unacknowledged and schedules delivery
  retry with bounded backoff.
- Repeated delivery failure remains visible as `RETRYABLE_ERROR`; the task is not
  discarded.
- Unsupported adapter or payload versions move to `QUARANTINED`.
- A malformed or missing price observation cannot silently become a loss.
- Graceful shutdown stops registration, consumes already accepted trades,
  commits outstanding transactions, and records the final health snapshot.
- Startup restores all nonterminal tasks and all resolved but unacknowledged
  results from the database.

## Incremental Migration

Migration uses shadow comparison and preserves a per-lane rollback switch.

1. Add the kernel, SQLite store, trace query, and infrastructure tests.
2. Register shadow tasks while the old collectors remain the only official CSV
   writers.
3. Compare `settlement_id`, price, outcome, lag, MFE, and MAE.
4. Migrate one lane at a time:
   - ten-minute pricing;
   - Polymarket two-leg;
   - cross-market probability;
   - Alpha Context;
   - Alpha Paper;
   - Microstructure multi-horizon markouts.
5. Grant official write ownership to a lane only after its shadow comparison
   passes.
6. Archive old pending JSON files and then remove duplicated scheduling logic.

A compatibility flag selects `legacy`, `shadow`, or `kernel` ownership for each
lane. Rollback changes ownership back to `legacy`; it does not rewrite settled
history.

## Testing And Acceptance

Infrastructure tests cover:

- duplicate task registration;
- ordered and out-of-order AggTrade batches;
- exact first-post-boundary price selection;
- equal-timestamp aggregate-trade-id ordering;
- late and invalid settlement;
- high/low path evidence;
- transaction rollback;
- restart recovery;
- result redelivery after failure;
- crash between CSV append and acknowledgement;
- unsupported adapter version quarantine;
- trace ordering and query output;
- multi-horizon task independence.

Every migrated lane receives focused compatibility tests that compare old and
new price, outcome, lag, MFE, MAE, CSV row, and terminal message.

The migration is accepted when:

- shadow results match legacy results for each lane;
- restart, duplicate registration, duplicate trades, and acknowledgement-window
  crashes never duplicate official CSV rows;
- trace queries show a complete lifecycle;
- health reporting exposes all unfinished or unhealthy states;
- current CSV paths, schemas, terminal output, and statistics remain unchanged;
- Live Alpha and strategy decisions remain unchanged;
- focused tests and the full `cargo fmt --check && cargo test` suite pass.

## Explicit Non-Goals

- No change to Alpha thresholds, registration, or strategy selection.
- No change to event-contract payoff or fixed-horizon semantics.
- No change to existing CSV schemas or their status as compatibility outputs.
- No external settlement service or distributed queue in the first phase.
- No wholesale migration of execution fill simulation.
- No removal of legacy collectors until their lanes pass shadow comparison.
