# Crowd Entry Settlement Rearm Design

## Problem

The standalone `crowd-entry-forecast` runtime releases its active contract after an acknowledged settlement, but it does not advance the probability lifecycle out of `FormalFrozen`. Every later probability observation therefore returns `LifecycleUpdate::None`, so the process remains alive without producing another formal signal.

## Decision

Keep settlement completion inside the probability lifecycle instead of resetting runtime state externally.

1. Add an explicit lifecycle operation that accepts the acknowledged settlement ID.
2. Permit settlement only while a formal signal is frozen, producing `LifecycleUpdate::Settled` and preserving the original signal ID.
3. Persist the settled lifecycle state and append the existing `formal_signal_settled` journal event before processing more observations.
4. Treat the first valid observation after `Settled` like an idle observation, allowing a new candidate or formal signal to start.
5. On startup, reconcile a restored `FormalFrozen` state against an already acknowledged SQLite result so a crash between database acknowledgement and runtime-state persistence cannot freeze the pipeline permanently.

This preserves the last terminal state for audit while rearming naturally on the next market observation. It does not change probability thresholds, Monte Carlo inputs, the fixed 600-second hold, settlement pricing, or research-only restrictions.

## Data Flow

`acknowledged SQLite result -> lifecycle settle transition -> settled journal/state -> active contract release -> next valid observation -> new candidate/formal signal`

The SQLite settlement store remains authoritative for delivery acknowledgement. Runtime state and journals mirror the lifecycle transition only after acknowledgement is reported.

## Error Handling

- Reject settlement when no formal signal is frozen.
- Reject an empty settlement ID.
- Preserve the frozen state if validation fails.
- Continue relying on the settlement dispatcher for idempotent acknowledgement; the lifecycle transition runs only for newly acknowledged results.
- Reapply the transition idempotently during startup reconciliation when SQLite is already acknowledged but runtime state is still frozen.

## Tests

- Lifecycle test: a formal signal can transition to `Settled`, retaining both identifiers.
- Lifecycle regression test: the next qualifying observation after `Settled` releases a new formal signal.
- Runtime probability controller test: settlement clears candidate simulation memory and exposes the terminal update.
- Existing Crowd Entry and settlement tests must remain green.
