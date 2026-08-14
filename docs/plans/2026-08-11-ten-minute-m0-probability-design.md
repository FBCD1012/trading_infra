# Ten-Minute M0 Probability Model Design

## Goal

Create a standalone, research-only probability system for the main ten-minute
pricing pipeline. It predicts the fixed wall-clock contract's final UP/DOWN
outcome from information available at M0 only. It must expose its probabilities
through a dedicated read-only CLI and must not depend on Crowd Entry, later
contract phases, Paper, or Live execution.

## Why M0 Is Separate

The existing ten-minute dataset contains observations at M0, M3, M5, and M8.
Aggregate probability scores are dominated by the easier late phases: the
current raw structural Brier score is about 0.249 at M0, but improves sharply at
M3, M5, and M8. A combined model could therefore appear useful without learning
an early edge.

The M0 model has a separate protocol, dataset filter, artifact identity,
validation state, prediction log, and CLI. Rows from M3, M5, or M8 are rejected
rather than down-weighted. The target remains the fixed wall-clock ten-minute
contract outcome relative to its frozen strike; it is not Crowd Entry's
signal-plus-600-second target.

At design time the timely M0 cohort contains 1,154 independent settled events
over about 264 hours: Asia 390, Europe 399, US 365, with an UP rate near 49%.
This is sufficient for a first regularized model and sealed OOS evaluation, but
not for a large unconstrained learner.

## Selected Model Family

Use a regularized generalized additive logistic model with frozen spline knots,
followed by chronological Platt calibration.

This is preferred because it can learn nonlinear feature responses while
remaining deterministic, auditable, and appropriately constrained for the
available independent-event count. GBDT remains a future challenger after more
data is available. A Markov or Monte Carlo path model remains a distinct future
path-probability model and will not be conflated with this terminal probability
model.

## Two Independent Models

### M0 Internal

The primary model uses only Binance-derived and locally computed inputs. It
continues to work when Polymarket is unavailable.

The fixed feature groups are:

- contract geometry: distance to strike, z-score to strike, remaining
  volatility;
- path and volatility: 60s, 180s, 300s, and 600s return, realized volatility,
  semivariance, and jump score;
- cross-venue Binance state: spot/perpetual lead, basis change, OI change, and
  OI acceleration;
- order book: microprice offset, L1/L5/L10 depth imbalance, MLOFI, spread, and
  order-book age;
- trade flow: 10s/30s/60s/180s/300s/600s imbalance and impact efficiency;
- behavior: cancel/execute imbalance, absorption, refill, liquidation impulse,
  flow state, CVD trend, and depth pressure.

Missing numeric values use a frozen training median plus an explicit missing
indicator. Categorical values use frozen levels plus an unknown indicator.
Missingness is never silently converted to zero.

### M0 Poly Challenger

The challenger uses the same internal feature vector and adds only strictly
aligned, timely Polymarket facts:

- aligned UP probability;
- 10-second and 30-second probability change;
- bid/ask spread;
- quote age and alignment offsets.

If the aligned market probability is absent, stale, or incompatible with the
same contract window, the challenger is unavailable for that event. Missing
spread may remain an explicit missing value when the aligned probability itself
is valid. The challenger does not replace the Internal result unless future OOS
evidence proves incremental probability quality.

Current M0 coverage supports this separation: aligned Polymarket probability is
present for about 72% of events, while spread is present for only about 40%.

## Leakage Controls

The training unit is one independent ten-minute event. Exactly one timely M0 row
may be admitted per event cluster. Duplicate M0 rows are rejected
deterministically.

The allowlist excludes:

- M3, M5, M8, and any later-phase observation;
- settlement price and outcome-derived fields;
- future MFE and MAE;
- post-M0 strike-crossing or path summaries;
- any model artifact trained through or after the prediction timestamp.

Feature extraction must prove that every input was available as of the M0 sample
timestamp. Model loading uses strict as-of semantics.

## Chronological Training And Validation

Events are sorted by settlement time and never randomly shuffled.

The initial development protocol is:

1. First 60%: fit the regularized GAM and generate expanding-window OOF scores.
2. Next 20%: fit the Platt calibration layer without changing feature choices.
3. Final 20%: sealed OOS evaluation; no model or threshold decision may read
   these outcomes before the artifact is frozen.
4. After freezing: collect at least 240 genuinely future events before the model
   can become shadow-actionable.

The model family, feature allowlists, regularization settings, split boundaries,
metric definitions, payoff, session boundaries, and volatility bucket
definitions are included in the protocol hash.

## Probability Acceptance Gates

The model may always emit an explicitly labelled research probability when a
valid frozen artifact exists. It may be labelled `future_oos_passed` only when
all of these conditions hold:

- at least 240 independent future events spanning at least 48 hours;
- at least 50 future events in each of Asia, Europe, and US;
- at least 50 future events in each frozen low, medium, and high volatility
  bucket;
- Brier score beats 0.25, the historical base-rate forecast, and the raw
  structural probability;
- the event-level bootstrap 95% confidence interval for Brier improvement has an
  upper bound below zero;
- Log Loss beats the base-rate and raw structural benchmarks;
- expected calibration error is at most 0.04;
- calibration slope and intercept do not show material systematic bias;
- high-confidence bands (`p >= 0.65` or `p <= 0.35`) have sufficient samples and
  independently pass calibration/error checks;
- no material session, volatility, direction, or missingness slice is worse
  enough to trigger a release blocker.

Probability values are not manually capped to make them look conservative.
Unvalidated probabilities remain visible but carry an explicit research/OOS
state and cannot become actionable.

## Challenger Comparison

Internal is evaluated on all eligible M0 events. The Poly Challenger is compared
with Internal only on the exact same quote-valid event subset. It must improve
both Brier score and Log Loss, and the event-level bootstrap comparison must not
support a degradation, before the CLI may label external enhancement as useful.

No automatic blend is created in v1. Both probabilities remain separately
auditable. A later ensemble requires its own predeclared training protocol and
future validation.

## Artifacts And Schemas

Use new, dedicated versioned files:

- `logs/ten_minute_m0_internal_model_v1.json`
- `logs/ten_minute_m0_poly_challenger_v1.json`
- `logs/ten_minute_m0_validation_v1.json`
- `logs/ten_minute_m0_predictions_v1.csv`

Model writes are locked and atomic. A failed fit or failed validation update
leaves the last valid artifact untouched. Schema and protocol mismatches make
the model unavailable; they never trigger a silent fallback to a differently
defined model.

The prediction CSV is append-only and records event identity, M0 timestamp,
target settlement timestamp, model/version/protocol identity, raw structural
probability, Internal probability, optional Poly probability, readiness state,
blockers, feature availability, and data-quality evidence. Incompatible schema
changes rotate the output rather than mixing headers.

## Runtime Data Flow

The existing main pipeline remains the sole owner of market collection and M0
sampling:

`main pipeline -> frozen M0 context -> strict as-of inference -> atomic runtime snapshot + prediction CSV -> dedicated CLI`

The model does not start another liquidity stream or duplicate the recorder.
Training is a separate deterministic research command that consumes settled
main-pipeline CSV data and writes frozen artifacts only after protocol checks.
Training failures cannot interrupt market collection.

## Dedicated CLI

Add a standalone command:

```bash
cargo run --release -- ten-minute-m0-probability \
  --config /Users/dongqing/trading_system/config.yaml
```

Also add:

```bash
bash scripts/start_ten_minute_m0_probability.sh
```

The CLI is a read-only monitor. It attaches to the existing main pipeline's
runtime snapshot and never starts, restarts, or supervises the collector,
Liquidity Service, Crowd Entry, Paper, or Live processes. When the main pipeline
is absent it displays `等待主管道数据源` and keeps waiting without restart loops.

The default display contains only:

- contract window and current M0 event identity;
- Internal UP/DOWN probability and direction;
- optional Poly Challenger probability and availability reason;
- artifact version and protocol identity;
- future OOS state and independent-event progress;
- Brier, Log Loss, ECE, high-confidence evidence, and active blockers;
- data age, order-book readiness, and external quote staleness.

Example provisional output:

```text
[M0概率] 10:20–10:30 · Internal UP 56.2% / DOWN 43.8%
状态：OOS验证中 · 独立验证 231/240 · Brier 0.238
[Poly增强] 当前不可用 · 报价陈旧 3.4s
```

Example validated output:

```text
[M0概率] 10:20–10:30 · 预测 UP 61.4% / DOWN 38.6%
模型：Internal v1 · 已通过未来 OOS
证据：未来事件 286 · Brier 0.221 · Log Loss 0.636 · ECE 0.031
```

The CLI does not convert research probability into a trading instruction.

## Failure Handling

- Missing model, protocol mismatch, corrupt artifact, or future-trained artifact:
  mark the M0 model unavailable and show the exact blocker.
- Order book not ready or stale: keep the existing raw structural benchmark but
  do not call Internal.
- Polymarket unavailable or stale: disable only the challenger.
- Missing optional absorption/refill fields: preserve missing indicators and
  expose coverage; do not substitute zero.
- Training non-convergence or non-finite values: reject the candidate artifact
  and preserve the prior valid model.
- Main pipeline unavailable: the CLI waits read-only and never restarts it.
- Runtime snapshot replacement failure: retain the previous readable snapshot,
  report staleness, and keep collection alive.

## Component Ownership

- `features`: typed M0 feature extraction and allowlists only.
- `research`: dataset admission, chronological fitting, calibration, metrics,
  bootstrap validation, slice gates, and artifact creation.
- `alpha`: serializable frozen artifacts and pure strict-as-of inference.
- `app`: M0 invocation, runtime snapshot, prediction CSV, and CLI display state.
- `scripts`: one read-only CLI launcher; no process supervision.
- `config`: dedicated artifact paths, freshness limits, and validation gates.

## Testing

Implementation follows test-driven development. Focused tests must prove:

- only timely M0 rows are accepted and events are unique;
- phase, target, and future-field leakage is rejected;
- chronological splits never cross event boundaries or train from the future;
- frozen feature encoding is deterministic and missingness is explicit;
- nonlinear GAM behavior and Platt fitting use only their declared cohorts;
- Internal and Poly comparisons use identical event subsets;
- Brier, Log Loss, ECE, bootstrap, session, volatility, direction, missingness,
  and high-confidence gates block and pass independently;
- artifact protocol/as-of checks and atomic persistence;
- append-only prediction schema rotation;
- the CLI is read-only, shows exact blockers, and does not contain service-start
  or restart behavior;
- absent/stale model or data does not stop main-pipeline collection;
- existing Crowd Entry, Alpha, Paper, Live, and all-strategy launch behavior is
  unchanged.

Before completion, run focused tests, `cargo fmt --check`, the complete test
suite, and a release build. The delivered model remains Research/Shadow unless
future OOS gates explicitly pass.
