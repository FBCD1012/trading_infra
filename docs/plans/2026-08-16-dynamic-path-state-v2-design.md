# Dynamic Path State v2 Design

## Goal

Build a research-only path model whose upper and lower excursion distributions
adapt causally to the market state visible at the 120-second and 180-second
observation points of each fixed ten-minute window. The model predicts path
only: upper and lower P50/P80/P95 excursions. It does not predict terminal
UP/DOWN, first-touch direction, or a trading action.

The active fixed Path-Shape runtime remains an isolated benchmark. Dynamic
Path v2 uses its own command, process lock, artifact directory, runtime state,
prediction ledger, settlement ledger, and console output. It must not modify or
restart M2, M3, or the current Path-Shape process.

## Why v2 Is Required

The first 419 future-OOS phase settlements show that the frozen Path-Shape
candidate behaves like a historical risk template rather than a sufficiently
dynamic forecast:

- marginal P80 coverage is 97.1% to 98.6%, far above the nominal 80%;
- marginal P50 coverage is 80.7% to 90.3%, far above the nominal 50%;
- recent realized P80 excursions are roughly 1.2 to 1.4 bps while frozen P80
  bands remain near 8.7 to 8.8 bps;
- low-barrier touch probabilities overstate realized touch rates by roughly
  three to five times; and
- forecast-to-realized correlations are weak while predicted band dispersion
  across windows is small.

The persistence and settlement lifecycle are useful and remain in place. The
inference core is not eligible as the requested dynamic path model.

## Approved Architecture

Dynamic Path v2 uses a hybrid architecture:

```text
final path distribution
    = frozen base path shape
    x causal current-market scale
    x causal fast/slow settlement calibration
```

Fully online coefficient refitting is rejected for v2 because the current
future-OOS sample is too small for stable continual refits and would make
restart recovery and audit harder. Settlement-only rolling calibration is also
insufficient because it cannot widen promptly when the current market state
changes before new labels arrive.

### Frozen Base Shape

The frozen base component provides the starting upper and lower
P50/P80/P95 shape for each phase. It is immutable within a candidate version
and remains available in every prediction record as the raw comparator.

### Current-Market Scale

At each observation, a fitted causal scale component estimates separate upper
and lower scale multipliers from data visible at that timestamp. Candidate
inputs include:

- absolute 10/30/60/180-second price changes;
- causal 60/180/300-second realized volatility and high-low range;
- short-versus-long momentum acceleration;
- CVD acceleration and price-flow alignment;
- flow decay and trade intensity; and
- liquidity vacuum, churn, and book-age facts when they pass existing quality
  gates and vary in the training data.

Quality and freshness fields remain blockers or diagnostics rather than being
used to conceal stale data. Constant, unavailable, or causally invalid inputs
must be excluded by the recorded feature recipe.

For one phase and one side, the immediate multiplier applies to all three raw
quantiles so that the base distribution shape is preserved. Quantile-specific
coverage differences are handled by the causal calibration layer.

### Dual-Speed Causal Calibration

Each phase/side/quantile combination maintains two append-only, settlement-fed
states:

- a fast state with an approximate six-hour memory; and
- a slow state with an approximate 48-hour memory.

Only evaluable, completed settlements may update these states. The update
observation is derived from the frozen prediction and realized excursion,
using a numerically stable log-ratio or equivalent monotone residual. The
training and validation implementation must predeclare the exact estimator,
effective sample size, decay, clipping, and fallback behavior.

The slow state is the normal anchor. The fast-state weight rises only when a
causal regime-change rule finds material disagreement supported by sufficient
effective samples. With insufficient evidence, the prediction falls back in
order to slow state, then current-market scale, then the frozen base. One
extreme window must not be able to set the next multiplier by itself.

### Four Independent State Families

State is separated into:

- 120-second upper excursion;
- 120-second lower excursion;
- 180-second upper excursion; and
- 180-second lower excursion.

This permits asymmetric expansion and contraction. The final values must be
finite, non-negative, and monotone:

```text
0 <= P50 <= P80 <= P95
```

Multiplier safety bounds must be declared before real-data evaluation and
reported whenever they bind. Bounds are safety controls, not a substitute for
calibration.

## Prediction And Settlement Lifecycle

The 120-second prediction observes the market two minutes into the fixed
ten-minute window and forecasts the remaining eight-minute path. The
180-second prediction observes three minutes into the window and forecasts the
remaining seven-minute path. They are not new ten-minute horizons.

At each phase:

1. resolve one high-quality causal snapshot;
2. compute and validate the dynamic feature recipe;
3. obtain the frozen base quantiles;
4. compute current-market upper and lower multipliers;
5. load the fast and slow states that existed before this prediction;
6. compute the predeclared blend and final monotone quantiles;
7. atomically persist the full prediction and state identity; and
8. freeze the prediction until the fixed window settlement.

No subsequent price, feature, state update, restart, or model artifact may
rewrite a frozen prediction.

At settlement, the runtime computes realized upper and lower excursions and
timing using the existing fixed-boundary path semantics. It first appends the
immutable settlement audit row, then applies at most one idempotent online
state update for the `window_id + phase` key. A settlement that is not
evaluable, has a broken path, or lacks a matching frozen prediction is recorded
with its reason but never updates calibration state.

## Persistence And Recovery

Dynamic Path v2 has a dedicated output directory and persists both compact
state and an auditable journal.

Each prediction row includes:

- window, phase, observation, settlement, and snapshot timestamps;
- frozen model, feature recipe, dynamic model, and state versions;
- raw upper/lower P50/P80/P95;
- a compact current-market feature summary;
- immediate upper/lower multipliers;
- fast and slow multipliers and their effective sample sizes;
- blend weights, fallback level, and bound indicators; and
- final frozen upper/lower P50/P80/P95.

Each settlement and update row includes:

- realized upper/lower excursions and extreme offsets;
- P50/P80/P95 coverage buckets;
- per-quantile residuals or ratios used by the updater;
- update eligibility and rejection reason;
- state identity before and after the update; and
- research-only, non-actionable markers.

Runtime persistence uses:

```text
atomic state snapshot JSON + append-only update journal CSV
```

Startup validates schema, candidate identity, journal continuity, and state
hashes. It reconstructs state from the last valid snapshot plus later journal
entries when required. Prediction, settlement, and online update writes are
idempotent by stable keys. A mismatched artifact or corrupted journal blocks
inference explicitly rather than silently resetting state.

## Independent CLI And Display

The launcher is separate, for example:

```bash
bash scripts/start_dynamic_path_oos.sh
```

It uses a dedicated binary target when practical, plus separate process lock,
runtime lock, logs, dashboard cursor, and artifact directory. Starting or
stopping it must not affect current Path-Shape, M2, or M3.

Compact output reports raw versus dynamic bands and the causal state used:

```text
[动态路径 120秒] 原始上/下P80=8.8/9.1bps | 动态=3.2/3.8bps |
状态=低波动收缩 | 快倍率=0.31 | 慢倍率=0.58 | 快权重=70%

[动态路径覆盖结算] 120秒=P80内 | 实际上/下=... | 分档=...
```

The terminal must state:

```text
RESEARCH ONLY | DYNAMIC PATH CANDIDATE | NO TRADE
```

## Validation Design

Dynamic Path v2 trains and evaluates only the six excursion quantiles. Touch
probabilities, terminal direction, and first-side classification are outside
the model-selection target.

Historical evaluation uses expanding chronological folds with an embargo.
Both phases of one fixed ten-minute window remain in the same role. Within
each validation fold, online state begins only from training/calibration data
and advances one completed validation window at a time. It can never consume a
label before the corresponding prediction.

Every fold compares:

1. the active frozen Path-Shape candidate;
2. a causal rolling featureless quantile baseline; and
3. Dynamic Path v2.

The candidate is eligible for future OOS only when all predeclared gates pass:

- aggregate Pinball loss beats the frozen Path-Shape comparator;
- both 120-second and 180-second Pinball loss do not lose to the causal rolling
  featureless baseline;
- marginal P50 coverage error is at most 7.5 percentage points;
- marginal P80 coverage error is at most 5 percentage points;
- marginal P95 coverage error is at most 3 percentage points;
- mean interval width is smaller than the frozen comparator while coverage
  remains inside the gates;
- at least two of three chronological validation periods improve jointly;
- controlled high-volatility inputs expand bands and controlled quiet inputs
  contract them;
- restart reconstruction produces byte-equivalent state and identical
  predictions; and
- missing data, duplicate settlements, and extreme outliers cannot poison the
  state.

Gates are evaluated separately by phase and side wherever applicable. No gate
may be weakened after observing real-data results. Failure persists an
explicit research-rejected candidate and report.

## Future OOS Promotion Boundary

Passing historical validation starts a new independent future-OOS run; it does
not replace the current model. The dynamic candidate must collect at least 300
new independent fixed windows before preliminary review. P95 tail conclusions
require at least 500 windows and remain provisional until the tail count is
adequate. The frozen model stays live as a benchmark throughout.

Promotion, trading integration, and fusion with M2/M3 are separate future
decisions. Dynamic Path v2 remains non-actionable in this design.

## Testing Requirements

Tests are written before implementation and cover:

- causal feature construction and missing-value propagation;
- phase/side state separation;
- fast and slow decay and effective sample size;
- regime-change blending and insufficient-sample fallback;
- multiplier bounds and monotone quantiles;
- prediction freezing and prevention of future-label leakage;
- settlement/update idempotency;
- snapshot plus journal recovery and corruption blocking;
- chronological fold isolation and online replay order;
- comparator metrics and every acceptance blocker;
- immutable artifact and state identities;
- dedicated CLI parsing, file isolation, and launcher ownership; and
- explicit non-actionable output with no UP/DOWN or trading decision.

Focused Dynamic Path tests run first. Formatting and the full Rust test suite
run before real-data training, and the immutable training report is inspected
before any future-OOS initialization.
