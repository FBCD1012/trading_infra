# Ten-Minute Three-Model Shadow Dashboard Design

## Goal

Expose the three frozen ten-minute probability candidates in the existing
one-click terminal display, including the full prediction lifecycle from event
start through fixed-boundary settlement, without changing Alpha, Paper, Live,
Crowd Entry, or any execution decision.

The user-facing aliases are:

- Model 1: `m2_z_only.v2` (`M2-Z`);
- Model 2: `m2_z_momentum.v2` (`M2-Z + 60s momentum`);
- Model 3: `m3_distance_shadow.v2` (`M3 settlement-distance shadow`).

All three remain research-only. The dashboard must always render
`actionable=false`, `RESEARCH ONLY`, and `NO TRADE` rather than presenting a
probability or directional lean as an executable strategy.

## Selected Approach

Keep `scripts/start_ten_minute_pricing_display.sh` as the public entry point.
Integrate the reusable M2/M3 research module into the active source tree,
launch a read-only live shadow scorer beside the existing future-OOS
supervisor, and add one compact three-model panel to the current single-writer
terminal renderer.

The alternatives were rejected for this iteration:

- reading only the existing future-OOS report would show cumulative and last
  settled performance but cannot show the current event before settlement;
- a separate browser dashboard would add a server, port, process lifecycle,
  and second operational surface without improving the underlying data
  contract.

No production launcher may depend on a temporary `.worktrees/...` path.

## Prediction Lifecycle

Each ten-minute event is represented by one lifecycle record with explicit
states:

1. `WAITING_FOR_WINDOW`: the next event identity and start/target boundaries
   are known, but the event has not started.
2. `WAITING_FOR_OBSERVATION`: the event has started and the scorer is waiting
   for the frozen model phase.
3. `PREDICTED`: a causal as-of snapshot passed freshness and protocol checks;
   the frozen model emitted exactly one probability.
4. `PENDING_SETTLEMENT`: the prediction is immutable and the target boundary
   has not yet produced an eligible settlement trade.
5. `SETTLED`: the first eligible Binance aggregate trade at or after the fixed
   target boundary determined the actual outcome.
6. `NOT_EVALUABLE`: the observation or settlement failed a required causal,
   freshness, identity, or timeliness gate. The system records a reason and
   never fabricates a prediction or result.

Model 1 and Model 2 share the M2 observation boundary but have independent
prediction records. Model 3 waits for the M3 observation boundary. Restarts
must reconstruct the same lifecycle without duplicating or changing a frozen
prediction.

## Start And Prediction Information

The current-event card shows:

- stable event ID;
- ten-minute window start time and fixed settlement target time in local time;
- elapsed time since start and countdown to target;
- candidate name and frozen model identity;
- scheduled phase (`M2` or `M3`) and scheduled observation time;
- actual prediction timestamp and prediction delay from the scheduled phase;
- causal snapshot timestamp and snapshot age;
- UP probability, DOWN probability, and a non-actionable research lean;
- feature values used by the frozen model;
- lifecycle status or a specific wait/rejection reason.

Before a model reaches its observation boundary, its row renders `WAIT` and a
countdown. After prediction, the recorded probability and feature values are
immutable. A probability of exactly 0.5 renders `NEUTRAL`; otherwise the lean
is merely the larger-probability direction.

## Settlement And Result Information

The last-settled card shows:

- event ID, window start, and target boundary;
- M0/open anchor price and timestamp;
- first eligible settlement price at or after the target and its timestamp;
- settlement lag in milliseconds and the price-source protocol;
- signed price change in USDT and basis points;
- actual outcome: `UP`, `DOWN`, or `FLAT` under the frozen label contract;
- each model's frozen predicted probability and research lean;
- per-model result: `HIT`, `MISS`, `NEUTRAL`, or `NOT EVALUABLE`;
- per-event Brier score for each evaluable model.

The result is determined only by the existing fixed-boundary settlement
contract. Path movement before the target never changes the label. If the
settlement is late or unavailable, the card states that directly and does not
infer an outcome from the latest market price.

## Cumulative Performance And Health

Below the lifecycle cards, one row per model shows the sealed future-OOS:

- event count;
- Brier score, Log Loss, AUC, and ECE;
- high-confidence error count/rate;
- current release blockers;
- model version and protocol hash;
- report age and last successful update.

A compact health line shows the shadow scorer state, future-OOS supervisor
state, input-feed freshness, and last error. Missing or stale inputs degrade
the affected model row explicitly rather than stopping the entire terminal.

## Runtime And Persistence

The live shadow scorer is read-only with respect to source market-data logs and
frozen model artifacts. It writes a dedicated atomic current-state JSON and an
append-only lifecycle CSV under the versioned M2 future-OOS output directory.
Its single-writer lock is separate from the settled future-OOS updater lock.

The terminal remains a single writer. It polls the compact state files,
deduplicates identical renders, redraws on lifecycle/data changes, and emits a
low-frequency heartbeat when nothing changes. The display process may restart
without restarting or resetting the background collectors.

## Failure And Safety Rules

- Model, protocol, feature-schema, or identity mismatch fails the affected
  prediction closed.
- A stale/non-causal snapshot produces `NOT_EVALUABLE`, never a backfilled live
  prediction.
- An existing prediction cannot be overwritten after new market data arrives.
- Settlement uses the same fixed-boundary protocol as the sealed future-OOS
  evaluator.
- No code path registers these candidates in Alpha, Paper, or Live.
- No order, position size, expected PnL, or trade instruction is displayed.

## Verification

Tests are written before implementation and cover:

- state transitions from window start through prediction and settlement;
- exact M2/M3 scheduling and countdown rendering;
- causal snapshot selection and stale-snapshot rejection;
- immutable probabilities across replay and restart;
- fixed-boundary settlement, lag, direction, hit/miss, and Brier calculations;
- flat, missing, and late settlement behavior;
- atomic/idempotent persistence and lock exclusion;
- terminal rendering for waiting, predicted, settled, stale, and partial-model
  states;
- launcher syntax, signal forwarding, and absence of temporary worktree paths;
- isolation proving Alpha, Paper, Live, Crowd Entry, and existing ten-minute
  pricing decisions are unchanged.

Final verification uses synthetic lifecycle fixtures, a replay of immutable
real source data, focused Rust and shell tests, formatting, the complete
relevant test suite, and a one-click smoke run of the integrated terminal.

### Verification Evidence (2026-08-14)

- `cargo fmt --all -- --check` passed.
- Focused Rust suites passed: 68 launcher/service tests plus 34 M2 dataset,
  model, training, artifact, future-OOS, live-shadow, and CLI tests.
- The Python dashboard suite passed all 3 lifecycle-rendering tests, and all
  four modified shell launchers passed `bash -n`.
- The complete `cargo test` suite passed with no failures (the existing large
  local-cache research cases remained explicitly ignored).
- A release build processed the production `*_v4.csv` sources and froze all
  three candidates for the live 09:20--09:30 Asia/Shanghai window: M2-Z
  `P(UP)=0.621721`, M2-Z+60s momentum `P(UP)=0.585354`, and M3 distance
  `P(UP)=0.925347`.
- Repeating the production update preserved the three frozen probabilities and
  their original output timestamp, while the terminal-event CSV remained at
  its header-only line count before settlement. This verifies restart/update
  idempotence on the real source layout.
- The rendered production dashboard showed the exact window start and target,
  prediction output times, snapshot ages, cumulative OOS metrics, and an
  explicit fixed-boundary settlement wait state. Every surface retained
  `RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.
- After the first live boundary settled, the production state retained both the
  new waiting window and the prior terminal window. A regression test and live
  render verified that the dashboard keeps the prior settlement price, outcome,
  lag, per-model HIT/MISS, and Brier visible alongside the new countdown.
