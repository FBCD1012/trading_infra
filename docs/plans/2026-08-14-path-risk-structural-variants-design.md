# PathRisk Structural Variants Design

## Goal

Train three materially different, direction-neutral variants of the existing
ten-minute PathRisk model. Every candidate predicts the remaining path to the
fixed ten-minute settlement boundary from observations at 120 and 180 seconds.
It does not predict the terminal UP/DOWN result and remains research-only,
non-actionable, and disconnected from trading.

## Why Structural Variants

The fixed-L2 sweep over 0.1, 0.3, 1.0, and 3.0 produced only 0.028810 to
0.208183 bps of mean absolute prediction difference. L2=0.1 had the best path
Pinball loss, but changing regularization alone did not create independent
models. The next experiment therefore changes how the same causal snapshot is
represented and how the two observation phases share information.

## Candidates

### Path-Stable

Use the eight stable market features: price changes over 10, 30, 60, and 180
seconds; CVD deltas over 10 and 60 seconds; flow decay; and ten-minute volume
profile delta. Exclude latency, order-book age, churn, and vacuum from the
fitted inputs. The last two were constant in the current training sample, and
the first two primarily describe observation quality rather than market path.

### Path-Shape

Use the Path-Stable inputs plus deterministic causal basis features describing
path shape: absolute momentum at each horizon, short-versus-long momentum
acceleration, short-versus-long CVD acceleration, price-flow alignment, and
price-volume-profile alignment. The fitted heads remain small L2-regularized
linear quantile/logistic heads. This captures limited nonlinearity without
introducing a tree or neural model that is unsuitable for the current sample
size.

### Path-Pooled

Pool 120-second and 180-second training rows, adding the observation phase and
phase-by-feature interactions. This lets both phases share statistical strength
while still producing phase-specific predictions for the 480-second and
420-second remaining horizons. Windows stay in one chronological split across
both phases, so the same event can never appear in training and validation.

## Model And Artifact Boundary

The existing PathRisk-v1 artifact and active OOS runtime remain unchanged.
Structural candidates use a research-only wrapper that records the feature
recipe, transformed feature names, fixed L2 value, fitted model, validation
evidence, source identity, and cutoff. Raw live features are transformed only
through the recorded deterministic recipe before inference. Candidate IDs and
the sweep ID are content-derived and reproducible.

Each candidate continues to estimate upper and lower excursion P50/P80/P95,
touch curves, and extreme-time P50/P80/P95. First-side probabilities may remain
inside the compatible fitted structure, but they are excluded from candidate
selection, terminal comparison, and acceptance blockers.

## Validation And Selection

All candidates use L2=0.1, the best path-loss value from the completed sweep.
They are evaluated on identical chronological expanding-window folds with an
embargo between fit and validation windows. The primary score is the mean
Pinball loss across upper/lower P50/P80/P95 excursion predictions. Reports also
show P50/P80/P95 joint coverage and the absolute deviation from nominal
50/80/95 percent coverage.

A candidate is accepted for later OOS consideration only when:

- aggregate path Pinball loss beats the featureless baseline by at least 1%;
- both the 120-second and 180-second phases beat their baselines;
- at least two chronological validation folds improve over baseline; and
- coverage remains within the declared tolerance rather than gaining Pinball
  performance through severe under- or over-coverage.

Failure does not weaken a gate. The candidate is persisted as
`research_rejected` with explicit blockers.

## Command And Persistence

Add a separate research command under `ten-minute-path-risk`, with its own
immutable output directory. It trains all three candidates in one reproducible
run, prints a compact comparison, and writes candidate artifacts, a shared
dataset manifest, and one structural-sweep report. It does not initialize,
restart, or modify the active PathRisk future-OOS runtime.

## Safety And Testing

Tests first cover exact feature recipes, causal missing-value propagation,
pooled split isolation, deterministic identities, pure-path selection blockers,
coverage calculations, immutable persistence, CLI parsing, and the absence of
terminal direction/trading decisions. Focused tests precede formatting and the
full Rust test suite. A real-data training run is required before any candidate
is recommended for future OOS.

## 2026-08-14 Real-Data Training Evidence

The immutable structural sweep is stored at
`artifacts/research_runs/ten_minute_path_risk_structural_sweep_v1/`. Its sweep
identity is
`sha256:2d4e3e78cccd7afd4ef09cf22aad20473c39fd8f82d20bbc6b1f8668b7df0ee3`,
its source identity is
`sha256:b7bcce407ae14b7d2f5e8c73210e17ac32cb4cf324f41ba1e2c2d055af88ab19`,
and its frozen data cutoff is `1786716600000` (2026-08-14 22:10:00 CST).
The source contains 1,625 independent fixed-boundary windows, of which 554
pass at least one phase's dataset gates. Structural validation uses the 321
windows with both phases present: 220 initial training windows, one embargo and
33 validation windows per fold, then expanding training counts of 254 and 288
with the same embargo and validation sizes.

| Candidate | Aggregate Pinball / baseline | Improvement | Improving folds | Maximum fold-phase coverage error | State |
| --- | ---: | ---: | ---: | ---: | --- |
| Path-Stable | 1.893864 / 1.906728 | +0.675% | 3/3 | 8.333% | research_rejected |
| Path-Shape | 1.836713 / 1.906728 | +3.672% | 3/3 | 8.333% | research_rejected |
| Path-Pooled | 1.899718 / 1.906728 | +0.368% | 3/3 | 9.848% | research_rejected |

Path-Shape is the clear path-loss winner. Its 120-second Pinball loss is
1.877572 versus a 1.985436 baseline (+5.433%), and its 180-second loss is
1.795853 versus 1.828020 (+1.760%). All three aggregate chronological folds
beat baseline. One 120-second fold has 36.36%/71.21%/92.42% P50/P80/P95 joint
coverage, however, producing 8.333% mean nominal-coverage error against the
predeclared 8% maximum. The gate is not weakened after seeing the result, so
Path-Shape remains rejected for future OOS despite its strong path loss.

Path-Stable and Path-Pooled both improve in all three folds, but their aggregate
improvements remain below the predeclared 1% materiality threshold and they
also exceed the per-fold coverage tolerance. None of the three candidates is
attached to the active future-OOS runtime. The next justified experiment is a
predeclared, training-only quantile calibration for Path-Shape; collecting more
complete two-phase windows is also required before reconsidering the gate.
