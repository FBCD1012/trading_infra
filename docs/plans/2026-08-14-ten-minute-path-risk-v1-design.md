# Ten-Minute PathRisk v1 Design

## Goal

Build a new, direction-neutral path-distribution model for ten-minute BTC
windows. It predicts the future price path from fixed observations at 120 and
180 seconds after the window opens, runs in a standalone research-only command,
and never loads or falls back to the existing M2/M3 or joint-path models.

## Scope

PathRisk v1 predicts only the path from the observation price to the fixed
ten-minute settlement boundary. It does not predict settlement UP/DOWN, vote
with other models, emit a trade recommendation, or change Alpha, Paper, Live,
M2/M3, Crowd Entry, or execution behavior.

Each eligible window produces two independent forecasts:

- `phase_120s` at window open plus 120 seconds;
- `phase_180s` at window open plus 180 seconds.

The two phases are trained and evaluated separately because they have different
remaining horizons and path distributions.

## Considered Approaches

1. Fixed touch classifiers at predefined `5/10/20 bps` barriers. This is easy
   to explain but imposes arbitrary scales that do not adapt to phase or market
   conditions.
2. A regularized conditional path-distribution model. It directly estimates
   upper and lower excursion quantiles, a continuous touch curve, excursion
   timing, and first-material-move probabilities. This is the selected approach
   because it is auditable, suitable for the current sample size, and avoids
   hard-coded risk bands.
3. A neural or generative sequence model. It could emit simulated full paths,
   but the current high-frequency continuous history is too short for a stable,
   reviewable first release.

## Data Contract

The dataset builder consumes raw ten-minute pricing anchors and raw
microstructure observations. It does not consume any probability, coefficient,
calibration, or artifact from M2/M3 or `joint_path_v6`.

For each fixed ten-minute window, the builder:

1. establishes the open and settlement boundary from a timely pricing record;
2. selects the latest causal, high-confidence, execution-grade snapshot no more
   than 2,000 milliseconds old at 120 and 180 seconds;
3. reconstructs the observed AggTradeLast price path after the selected
   snapshot and through the fixed settlement boundary;
4. rejects paths with an unreliable boundary, source mismatch, excessive
   internal coverage gap, or late settlement;
5. derives direction-neutral labels relative to the observation price.

Labels include:

- maximum upward excursion in bps and its first timestamp;
- maximum downward excursion in bps and its first timestamp;
- total path range in bps;
- the first material side: upper, lower, or neither;
- upper-then-lower and lower-then-upper path-order indicators;
- settlement-relative coverage metadata used only for label validation.

The material-move scale is learned from training data separately for each phase.
It is never fitted on selection, holdout, or future-OOS windows.

## Causal Feature Contract

Only values known by the scheduled observation may enter inference:

- 10/30/60/180-second returns;
- realized volatility, upper/lower semivariance, and jump score;
- CVD, trade-flow imbalance, and flow-decay state;
- L1/L5/L10 depth imbalance, spread, and microprice offset;
- OI change, basis change, and spot-perpetual lead;
- distance to the fixed settlement line;
- snapshot/order-book ages and the fixed phase.

Missing optional features use explicit missingness indicators. Snapshot or feed
quality failures are blockers, not imputed model inputs.

## Model Contract

PathRisk v1 is a fitted statistical model with two frozen phase-specific heads.
It estimates:

- conditional P50/P80/P95 maximum upward excursion;
- conditional P50/P80/P95 maximum downward excursion;
- conditional excursion-time quantiles;
- a monotone continuous touch-probability curve for each side;
- upper-first, lower-first, and neither-first probabilities;
- a conditional central path interval.

Quantile outputs are projected into non-crossing order. Touch curves are
projected to be monotone in the requested barrier. Every transformation and
phase-specific scale is fitted inside the training partition and persisted in
the artifact.

Example output:

```text
[路径开始·120秒]
上冲 P50/80/95=3.2/7.6/14.1bps
下探 P50/80/95=5.1/10.8/18.4bps
先有效上冲=31% | 先有效下探=64% | 未形成=5%
预计区间=-10.8～+7.6bps
```

No output may contain a settlement-direction call, majority vote, or trading
instruction.

## Training And Validation

Rows are grouped by complete ten-minute window. The 120-second and 180-second
rows from one window never cross a split boundary.

The sequence is chronological training, embargo, parameter selection, embargo,
and final holdout. Expanding walk-forward validation uses the same window-level
grouping. Learned material-move scales, feature normalization, regularization,
quantile parameters, and touch curves are refitted inside each training fold.

Each phase requires at least 240 independent eligible training windows. Reports
must include sample counts, rejected-label reasons, session and volatility
coverage, quantile pinball loss, empirical P50/P80/P95 coverage, first-side
probability metrics, and comparisons with an unconditional phase-only path
baseline.

Research gates require:

- final-holdout and walk-forward pinball loss better than the frozen phase-only
  baseline;
- reasonable P50/P80/P95 empirical coverage;
- first-side Brier or log loss better than the phase-frequency baseline;
- at least Asia, Europe, and US session coverage;
- at least two observed volatility regimes;
- no data-identity, causality, or artifact blocker.

Passing discovery gates creates a frozen artifact in `COLLECTING_OOS` state.
It never changes `actionable=false`.

## Persistence And Identity

The immutable JSON artifact stores:

- model and schema versions;
- training start and cutoff;
- source paths, row counts, and SHA-256 hashes;
- feature names, normalization, missingness contract, and regularization;
- phase-specific material scales, quantile/timing parameters, touch curves, and
  first-side parameters;
- selection, holdout, and walk-forward metrics;
- blockers, state, and `actionable=false`.

The future-OOS directory is `logs/ten_minute_path_risk_v1/` and contains an
identity JSON, restart-safe runtime state, append-only prediction CSV,
append-only settlement CSV, atomic report JSON, lock, and runtime log.

Updates fail closed on artifact hash, protocol, cutoff, source, or identity
mismatch. There is no compatibility fallback to any old model.

## Standalone Command And Runtime

PathRisk has its own CLI group and launcher:

```bash
cargo run --release -- ten-minute-path-risk train
cargo run --release -- ten-minute-path-risk status
bash scripts/start_ten_minute_path_risk.sh
```

The launcher uses a prebuilt release binary, enforces one instance, and owns its
signal lifecycle. It is not embedded in the M2/M3 dashboard and is not started
by `start_all_strategy_research.sh`.

At runtime it emits only:

- `[路径开始·120秒]` once for an eligible 120-second forecast;
- `[路径更新·180秒]` once for an eligible 180-second forecast;
- `[路径结算]` once after a reliable fixed-boundary path is available;
- a concise `NOT EVALUABLE` event with a specific reason when a phase or path
  fails closed.

Restarting restores current-window state and never duplicates a prediction or
settlement row.

## Failure Handling

- Missing or stale entry snapshot: phase is not evaluable.
- Non-high-confidence or non-execution-grade entry snapshot: phase is not
  evaluable.
- Excessive path coverage gap, price-source change, or settlement lag above
  5,000 milliseconds: settlement is not scored.
- Missing or mismatched artifact: process exits without fallback.
- Concurrent writer: lock acquisition fails with an explicit message.
- Malformed source rows: counted by reason when safe to skip; identity and
  causality errors remain fatal.
- Partial writes: atomic JSON replacement and append ordering preserve restart
  recovery.

## Testing And Verification

Tests are written first and cover exact 120/180-second causality, path-label
reconstruction, source and gap rejection, grouped chronological splits,
non-crossing quantiles, monotone touch curves, probability normalization,
artifact identity, deterministic inference, strict post-cutoff admission,
idempotent restart, atomic persistence, lock exclusion, standalone CLI parsing,
concise Chinese display, launcher isolation, and `actionable=false` invariants.

Focused tests run before the complete `cargo fmt --check && cargo test` suite.
A real-data training run must persist the new artifact and report its actual
sample counts and metrics. The live collector starts only if that artifact is
internally valid; research-gate failure remains visible and cannot be presented
as a successful model result.
