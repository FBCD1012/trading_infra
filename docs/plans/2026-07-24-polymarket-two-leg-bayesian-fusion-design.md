# Polymarket Two-Leg Bayesian Fusion Design

## Goal

Convert two sequential Polymarket five-minute BTC direction contracts into an
as-of ten-minute path probability, compare that probability with an independent
Binance ten-minute fair probability, and produce a research-only fused posterior
and fixed-payoff expectancy.

The new path must not change legacy Alpha, Paper, or Live behavior.

## Selected Approach

Three approaches were considered:

1. Multiply the two five-minute Up probabilities. This is rejected because the
   two contracts use different starting prices and binary direction loses the
   magnitude of the first five-minute move.
2. Fit a direct Logistic/GAM model over the two quotes and Binance features.
   This remains the required benchmark, but it does not expose the path
   semantics the research is intended to study.
3. Use a discrete price-distance Markov model for the two Polymarket legs,
   preserve an independent Binance probability channel, and use a
   correlation-aware dynamic Bayesian filter for fusion. This is selected.

## Non-Negotiable Invariants

- Polymarket-only and Binance-only probabilities remain independently
  reproducible.
- A quote may be used only when its event timestamp is at or before the sample
  timestamp.
- The second five-minute leg cannot be observed before its contract starts.
- The two five-minute probabilities are never multiplied directly.
- Polymarket and Binance are not treated as conditionally independent without
  an empirically calibrated correction.
- Missing, stale, wide-spread, wrong-contract, or sleep-interrupted data remains
  unavailable rather than being imputed to a neutral probability.
- Event-contract expectancy always uses WIN `+0.8R`, LOSS `-1.0R`.
- All new behavior remains Research-only. Automatic Paper and Live
  registration remain disabled.

## Time Protocol

For a ten-minute event beginning at `T0`:

```text
ten-minute window: [T0, T0 + 600s)
first Poly leg:    [T0, T0 + 300s)
second Poly leg:   [T0 + 300s, T0 + 600s)
```

Intervals are left-closed and right-open. All matching uses UTC epoch
milliseconds. Local time is display-only.

The contract pair is valid only when Gamma metadata satisfies:

```text
C1.start == T0
C1.end   == T0 + 300s
C2.start == T0 + 300s
C2.end   == T0 + 600s
```

The slug timestamp is used for discovery, but Gamma start/end metadata is the
source of truth. A configurable clock tolerance may absorb sub-second metadata
rounding; it must not permit a different five-minute interval.

At the existing sample phases:

```text
M0: C1 is observed; C2 is represented by a historical second-leg prior.
M3: C1 is refreshed; C2 remains prior-only.
M5: the Binance midpoint state is observed and C2 becomes active.
M8: C2 is refreshed for the near-settlement posterior.
M10: the ten-minute outcome and all model inputs are settled.
```

## Probability Channels

Every sample exposes three distinct channels:

```text
p_poly_10m  Polymarket-only two-leg path probability
p_bn_10m    Binance-only calibrated ten-minute probability
p_fused_10m correlation-aware dynamic Bayesian posterior
```

The comparison layer also records:

```text
raw_probability_gap = p_bn_10m - p_poly_10m
logit_probability_gap = logit(p_bn_10m) - logit(p_poly_10m)
lead_lag_state
gap_duration_ms
gap_change_10s
gap_change_30s
```

`p_fused_10m` is used for final expectancy. The independent channels remain in
the record so the fusion model cannot validate itself against one of its own
inputs.

## Polymarket-Only Markov Projection

The latent path state is the Binance price distance from the ten-minute strike,
scaled by remaining volatility:

```text
z = (current_price - ten_minute_strike) / remaining_volatility
```

Version 1 uses five states:

```text
FarBelow
Below
NearStrike
Above
FarAbove
```

The frozen Markov artifact owns the state boundaries, transition counts,
Dirichlet smoothing strength, training cutoff, feature version, and protocol
hash.

Transitions are conditioned on a deliberately small context:

```text
leg_index
sample_phase
volatility_bucket
start_distance_state
Poly probability bucket when the leg is observable
```

Binance order flow, CVD, depth pressure, and VP are excluded from this model.
They belong to the independent Binance channel.

Before M5, the second-leg transition is marginalized over its frozen historical
prior. At M5 and M8, the actual intermediate Binance distance state and the
as-of C2 quote replace that prior. The final Polymarket probability is the sum
of terminal state mass above the original ten-minute strike.

## Binance-Only Probability

The Binance channel reuses the frozen ten-minute fair model and its strict
as-of inference. Its feature allowlist must exclude all Polymarket and fused
fields.

If only the raw structural probability exists, it may be logged but
`bn_probability_ready` remains false. A probability is eligible for fusion only
when the frozen model:

- was trained strictly before the sample;
- passed future-only validation;
- matches the current feature and protocol hashes; and
- is not drift-blocked.

## Dynamic Bayesian Fusion

The dynamic Bayesian filter operates across M0, M3, M5, and M8.

The hidden state is the five-state distance path. Observations are:

- the Polymarket-only path probability bucket;
- the Binance-only probability bucket;
- sample phase;
- volatility bucket;
- quote quality;
- previous fused posterior bucket.

To avoid a naive independence assumption, the Poly likelihood is calibrated
conditional on the Binance probability bucket and phase:

```text
LR_poly_given_bn =
  P(poly_bucket | final_up, bn_bucket, phase)
  /
  P(poly_bucket | final_down, bn_bucket, phase)
```

The filter applies Dirichlet smoothing and a deterministic backoff hierarchy:

```text
phase + volatility + bn_bucket + poly_bucket
phase + bn_bucket + poly_bucket
phase + gap_direction
global
```

Every posterior reports independent event count, effective sample size, and
backoff level. It is not ready when the selected level has insufficient
evidence.

A simple Logistic/GAM stacker over the same as-of inputs is trained as a
mandatory benchmark. The DBN may progress only when it beats that benchmark
out-of-sample on Brier score without materially worse ECE.

## Decision Semantics

The system classifies the relationship before producing guidance:

```text
ConsensusUp
ConsensusDown
PolyLeading
BinanceLeading
DivergenceReversal
ConflictNoEdge
Unavailable
```

For `p_fused_10m` defined as the probability of Up:

```text
EV_UP   = 1.8 * p_fused_10m - 1
EV_DOWN = 1.8 * (1 - p_fused_10m) - 1
```

The point-estimate no-trade zone is:

```text
0.4444 <= p_fused_10m <= 0.5556
```

Research guidance additionally requires the confidence interval to clear the
relevant break-even boundary. A large Poly/Binance gap alone is never a trade
signal.

## Data Contracts

Parallel migration uses dedicated versioned files:

```text
logs/poly_two_leg_samples_v2.csv
logs/poly_two_leg_markouts_v2.csv
logs/poly_two_leg_pending_v2.json
logs/poly_markov_model_v2.json
logs/cross_market_fusion_model_v2.json
artifacts/research_runs/poly_two_leg_*.json.gz
artifacts/research_runs/cross_market_fusion_*.json.gz
```

Each sample records both contract IDs, both contract clocks, quote event and
receive times, ages, spreads, normalized binary probabilities, intermediate
Binance price, distance state, all three probability channels, readiness flags,
blockers, and protocol hashes.

Readiness is split:

```text
raw_poly_ready
poly_pair_ready
poly_projection_ready
bn_probability_ready
fusion_ready
```

The current ten-minute pricing v2 files continue unchanged during shadow
validation. A future ten-minute pricing v3 schema may embed the new features
only after promotion criteria pass.

## Training And Validation

All training and evaluation is grouped by independent ten-minute event.

- Chronological calibration precedes model freezing.
- Future-only validation begins after the artifact training cutoff.
- No event may occur in more than one split.
- M0/M3/M5/M8 rows from one event have total event weight one.
- Ten-minute block bootstrap supplies confidence intervals.
- Two-hour windows measure positive EV and Edge stability.
- Reports include Brier, log loss, ECE, calibration slope/intercept, coverage,
  backoff use, lead/lag recovery time, EV, baseline EV, and
  `edge_vs_baseline`.

Minimum freeze gates:

```text
300 independent calibration events
at least 72 hours of span
at least 50 events per UTC session
no incomplete two-hour source window
no stale or future quote in the accepted cohort
```

Minimum review gates:

```text
500 independent future events
at least 30 independent two-hour windows
out-of-sample ECE <= 0.04
Brier better than base-rate and Logistic/GAM benchmarks
positive EV and Edge confidence lower bounds
positive Edge in at least 75% of validation windows
stable behavior across Asia, Europe, and US sessions
```

These gates produce `QualifiedForReview`, never automatic Paper or Live
registration.

## Failure Handling

- Missing C1: the Poly path is unavailable for the event.
- Missing C2: M0/M3 may remain prior-projected; M5/M8 fusion is unavailable.
- Quote age or spread failure: reject only the affected phase.
- Sleep or markout lag: invalidate the affected event for model training.
- Contract mismatch: retain raw context for diagnostics but do not project.
- Model/hash mismatch: log raw channels and block fusion.
- Fusion persistence failure: record an SLO failure without stopping Binance
  market-data collection.

## Migration

1. Add the time protocol and pair assembler without changing existing output.
2. Record two-leg samples and settlements in parallel.
3. Freeze a Polymarket-only Markov model after calibration gates pass.
4. Expose independent Poly and Binance probabilities.
5. Train and validate DBN and Logistic/GAM fusion models.
6. Run future-only shadow validation.
7. Add the feature to ten-minute pricing v3 only after explicit approval.
8. Keep Paper and Live disabled until a separate strategy review.

## Success Criteria

- Current strict ten-minute alignment is no longer the only way to use a
  five-minute contract.
- No future C2 quote can enter M0 or M3.
- Every projected probability is reproducible from frozen artifacts.
- Poly-only, Binance-only, and fused probabilities remain separately
  auditable.
- The DBN beats both raw channels and the simple stacker out-of-sample.
- Fixed-payoff EV uses the same event-contract semantics as the rest of the
  system.
- Legacy Alpha, current Paper, and Live behavior are unchanged.
