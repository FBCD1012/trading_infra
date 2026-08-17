# M4 Post-Pair Ten-Minute Shadow Design

## Objective

Create an isolated research-only M4 workflow whose ten-minute forecast begins only after both the M2 and M3 phase predictions exist. The workflow must retrain against the new settlement rule, run through a standalone CLI, accumulate forward OOS evidence, and never affect live or paper trading.

## Why this is a new model

The existing M4 dual-head model predicts the original event outcome at `T0+600s` relative to the original `T0` strike. The new task activates after the M3 observation near `T0+180s` and predicts a complete additional ten minutes. Reusing the old M4 output as the final probability would mismatch both strike and label.

The existing frozen M2 and M3 probabilities therefore become input features for a new meta-model. They are not treated as final probabilities for the new horizon.

## Settlement contract

For an event with valid M2 and M3 phase predictions, let `T*` be the timestamp of the high-quality causal snapshot used for the M3 prediction. Define:

```text
strike_price = BTC price at T*
target_settlement_ms = T* + 600_000
actual_up = settlement_price > strike_price
```

The settlement source must be `AggTradeLast`, sampled no earlier than the target and no more than five seconds late. A flat outcome, missing causal snapshot, ambiguous source, or late settlement is not evaluable.

`T*` is the market-data timestamp, not the process wall clock. Runtime delay or restart must not change the economic contract.

## Historical feasibility audit

The current M4 recovery ledger contains 597 independent events. Of these:

- 471 contain both M2 and M3 rows;
- 465 can be joined to both `T*` and `T*+600s` prices within five seconds;
- 464 have both prices within two seconds;
- 462 remain after excluding flat labels.

The join is possible because the original event's three-minute sample at `T0+180s` aligns with the next ten-minute window's three-minute sample at `T0+780s`.

These samples are sufficient for preliminary chronological training and a sealed holdout, but not for release authorization.

The recovery ledger establishes label feasibility, but it is not the primary source of phase probabilities. Recomputing phase probabilities with a model fitted on the same recovered events would leak training information. The primary training table therefore uses the append-only future-OOS event stream, whose probabilities were emitted by already-frozen models. A strict audit found 410 events containing M2-Z, M2-momentum, and M3 OOS predictions plus a non-flat post-pair label within the five-second price tolerance.

## Candidate models

Use the previously emitted frozen OOS probabilities without refitting their source models. Compare a small, regularized candidate family:

1. M2-Z probability only;
2. M2-momentum probability only;
3. M3 probability only;
4. joint M2-Z and M3 logits;
5. joint M2-momentum and M3 logits;
6. the better joint pair plus one bounded disagreement or interaction term.

Use chronological expanding folds for development selection. Do not randomize events. Select by development OOF Log Loss, then Brier, while enforcing ECE and high-confidence-error non-regression. Seal the latest 100 independent events as the final holdout and keep the earlier approximately 310 events for development.

The joint model may be called a fusion model only if it beats fixed `0.5`, M2-only, and M3-only baselines on the same sealed holdout. Otherwise persist the comparison as rejected research evidence and do not create a candidate.

## Standalone runtime architecture

Add an independent M4 post-pair state engine. It reads the raw pricing sample stream, microstructure snapshots, and settlement stream directly. It may reuse shared parsing and feature derivation helpers, but it must not read or depend on the M2 live-state file.

The state engine performs this lifecycle:

1. discover the causal M0 event anchor;
2. compute and freeze the M2 prediction at `T0+120s`;
3. compute and freeze the M3 prediction at `T0+180s`;
4. activate one complete M4 post-pair forecast only when both predictions exist;
5. freeze the M3 snapshot price as the new strike;
6. settle at `T*+600s`;
7. append one immutable terminal record and update OOS diagnostics.

The runtime requires exactly the source probabilities used by the selected post-pair specification. If the selected specification uses M2 momentum and the causal snapshot lacks 60-second momentum, the event is not evaluable; the frozen source model does not contain a missingness feature. A specification using M2-Z and M3 does not require momentum. Both stages still require a fresh, high-confidence, execution-grade causal snapshot.

## CLI and launcher

Add these commands:

```text
trading_system ten-minute-m4 train-post-pair
trading_system ten-minute-m4 post-pair-status
trading_system ten-minute-m4 shadow init
trading_system ten-minute-m4 shadow update
trading_system ten-minute-m4 shadow status
```

Add a one-command launcher:

```text
scripts/start_ten_minute_m4_shadow.sh
```

The launcher initializes an empty output directory when required, then updates at a configurable interval. A lifetime single-instance lock prevents duplicate launchers. A short-lived atomic state lock protects each update.

## Isolated artifacts

Default runtime output:

```text
logs/ten_minute_m4_post_pair_oos_v1/
```

Persist versioned artifacts for:

- source and model identity;
- frozen model copy;
- live lifecycle state;
- append-only terminal event CSV;
- OOS metrics report;
- training dataset, fitted candidates, comparison, and sealed-holdout report.

Initialization refuses to overwrite an incompatible identity. State and reports use atomic durable replacement. Terminal CSV rows are deduplicated across restarts.

Every schema and nested prediction remains `actionable=false`. CLI output must state `RESEARCH ONLY` and `NO TRADE`.

## Runtime display

Before M3, show that M2 is frozen and M3 is pending. After both predictions exist, show:

- M2 UP/DOWN probability;
- M3 UP/DOWN probability;
- final post-pair probability if a trained candidate exists;
- disagreement between phase probabilities;
- new strike price and its timestamp;
- countdown to `T*+600s`;
- data freshness and any blocker;
- settled result and cumulative OOS metrics.

The display is observational and cannot alter the lifecycle or prediction.

## Failure handling

- Missing or stale phase snapshot: mark that phase not evaluable after the grace period.
- Only one valid phase: do not activate the post-pair forecast.
- Invalid model hash or training cutoff violation: fail closed.
- Missing settlement: remain pending until the five-second grace expires, then mark not evaluable.
- Duplicate launcher: exit once with a permanent ownership status; never kill the current owner.
- Restart: reload the frozen identity and state without recomputing or duplicating past predictions.

## Verification

Use test-driven development. Required coverage includes:

- the new target is exactly 600 seconds after the M3 causal snapshot;
- the new strike equals the M3 snapshot price;
- both phase predictions are required before activation;
- the model cannot use observations at or after its settlement target;
- historical joins respect timestamp tolerances and exclude flat labels;
- chronological folds and the sealed holdout do not leak future events;
- restart and repeated updates do not duplicate predictions or terminal rows;
- stale snapshots, late settlement, hash mismatch, and duplicate launchers fail closed;
- all artifacts and console output remain research-only and non-actionable;
- focused Rust and shell tests pass, followed by formatting and the full all-target regression suite.

## Strategy impact

This work changes only research training, research state orchestration, CLI output, and shadow data collection. It does not change Alpha rules, paper execution, live execution, existing M2/M3 models, or the original M4 artifacts.
