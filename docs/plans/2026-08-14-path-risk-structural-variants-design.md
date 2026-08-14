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
