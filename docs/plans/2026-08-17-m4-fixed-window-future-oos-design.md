# M4 Fixed-Window Future OOS Design

## Goal

Add an isolated, research-only future-OOS lifecycle for the retained M4 dual-head
model. The recorder freezes the current blended v3 artifact, consumes causal M2/M3
live-shadow predictions, predicts the original fixed ten-minute target, and reports
probability quality after settlement without changing any trading behavior.

## Frozen target and model

- Model source: `m4_dual_head_blended_model_v3.json`.
- The model is copied into the OOS directory at initialization and bound by its
  validated artifact hash plus a byte-level SHA-256 source hash.
- Target protocol remains the original window: strike is the BTC price at `T0`,
  settlement is at `T0+600s`, and UP means final price is strictly above strike.
- M2 and M3 are separate phase-head predictions for the same event and settlement.
- Every artifact remains `RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.

## Architecture

The implementation belongs in `research::ten_minute_m4` and adds a dedicated
`future_oos` module. It reads `m2_live_shadow_state_v1.json`, validates its identity
and causal timestamps, extracts the Z-plus-momentum values frozen by the M2 momentum
candidate and the strike-distance value frozen by the M3 candidate, converts them
to the corresponding M4 dual-head inputs, and scores them using the frozen model.
The source state already records these features at observation time and adds the
settlement later, so no upstream schema change is required.

The CLI exposes a nested lifecycle:

```text
ten-minute-m4 oos init
ten-minute-m4 oos update
ten-minute-m4 oos status
```

An operational launcher repeatedly calls `update` and `status`. It does not own or
restart the upstream M2/M3 live shadow; missing or stale upstream data is displayed as
a data-health blocker instead of being hidden.

## Genuine future-OOS boundary

Initialization stores `oos_start_ms`. Only live predictions whose prediction time and
target window are strictly after the frozen boundary are eligible. Existing shadow
events are never backfilled into the future cohort. Re-running `update` is idempotent
by `(event_cluster_id, phase, observation_time_ms, target_settlement_ms)`.

The updater refuses to proceed when:

- the frozen model copy or its identity changes;
- the M2 live-shadow identity or schema changes;
- a row is non-causal, non-finite, actionable, or inconsistent with the fixed target;
- duplicate keys disagree;
- a settled M2/M3 pair disagrees on the event label.

## Persisted artifacts

The isolated output directory contains:

- `m4_future_oos_identity_v1.json`: immutable protocol, paths, hashes, and start boundary;
- `m4_future_oos_state_v1.json`: restart-safe counters and last update state;
- `m4_future_oos_events_v1.csv`: one prediction row per event phase;
- `m4_future_oos_report_v1.json`: combined, M2-head, and M3-head diagnostics;
- `model/m4_dual_head_blended_model_v3.json`: frozen model copy;
- a lock file used only during atomic update.

State and report files use atomic replacement. The CSV is rebuilt deterministically
from validated state so a crash cannot append a half-row or double-count an event.

## Metrics and display

Settled rows report Brier, Log Loss, AUC, ten-bin ECE, high-confidence sample count,
and high-confidence error rate. Combined metrics use equal total event weight: when
both phases exist, each phase receives half of that event's weight. Phase reports
remain separate so M3 volume cannot hide M2 degradation.

Status output also includes pending rows, complete paired events, source-state age,
latest observation time, model hash, OOS start time, and explicit blockers. No
direction is presented as a trading recommendation.

## Operations

The launcher is `scripts/start_ten_minute_m4_future_oos.sh`. Defaults point to the
current v3 blended model, the M2/M3 live-shadow directory, and a new isolated directory
`logs/ten_minute_m4_future_oos_v1`. It initializes only when no state exists, then
polls at a configurable interval. Signal handling waits for the active child and
exits cleanly without spawning a restart loop.

## Verification

Tests cover initialization boundaries, model freezing, future-only filtering,
dual-head dispatch, settlement and metrics, idempotent restart, conflicting rows,
CLI parsing/output, launcher syntax/defaults, and regression of the retired
Post-Pair surface. Focused M4 and M2 future-OOS tests run first, followed by formatting
and the complete Rust test suite.
