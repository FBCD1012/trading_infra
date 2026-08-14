# PathRisk L2 Variants Design

## Goal

Pre-train several variants of the existing direction-neutral PathRisk-v1 model
that differ only in L2 regularization. Compare them on identical causal data and
chronological splits before deciding which variants, if any, should join the
standalone future-OOS runtime.

## Frozen Contract

This experiment does not create a new model family. Every candidate keeps the
current PathRisk-v1 feature contract, labels, fixed 120/180-second observation
points, optimizer, missingness encoding, quality gates, learned material scale,
path outputs, and research-only safety state. No M2/M3 probabilities, settlement
UP/DOWN forecast, voting, or trading behavior may be introduced.

The only experimental variable is the coefficient L2 penalty. The fixed
candidate set is:

- `l2_0_1`: L2 = 0.1, relatively responsive;
- `l2_0_3`: L2 = 0.3, the current PathRisk-v1 reference;
- `l2_1_0`: L2 = 1.0, conservative;
- `l2_3_0`: L2 = 3.0, strongly regularized.

The current production research artifact and its running OOS directory remain
untouched during pre-training.

## Candidate Training And Comparison

The raw markout and microstructure sources are loaded once into one immutable
dataset. All candidates receive the same grouped chronological
training/selection/holdout windows and embargo. Each candidate is fitted with a
single fixed L2 value; it may not internally select a different penalty.

Each candidate persists to its own immutable directory beneath one sweep run.
The comparison report includes, separately for 120 and 180 seconds:

- training, selection, and holdout counts;
- holdout Pinball Loss and improvement versus the feature-free phase baseline;
- P50/P80/P95 empirical coverage;
- first-material-side Brier and LogLoss versus the phase-frequency baseline;
- blockers and `actionable=false`;
- pairwise mean absolute differences between candidate path-quantile
  predictions on the identical holdout rows.

The pairwise difference section prevents nearly identical parameter variants
from being presented as independent evidence. Historical holdout results are
diagnostic and must not be used as future-OOS proof.

## Artifacts And CLI

Add a standalone command under the existing PathRisk group:

```bash
trading_system ten-minute-path-risk l2-sweep \
  --l2 0.1 --l2 0.3 --l2 1.0 --l2 3.0 \
  --output-dir artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1
```

The command writes one artifact per candidate plus a deterministic JSON
comparison report and prints a compact Chinese table. It refuses duplicate,
non-finite, zero, or negative penalties and never overwrites an existing sweep.

## Selection Rule

No candidate is automatically added to the live runtime. After reviewing the
pre-training report, a candidate is eligible for future OOS only if it:

1. beats the same feature-free baseline on holdout Pinball Loss for both phases;
2. beats the phase-frequency baseline on first-side LogLoss for both phases;
3. has no coverage or data blocker; and
4. produces materially different holdout path distributions from the current
   L2=0.3 reference.

This stage produces evidence, not an ensemble, vote, or promotion.

## Safety And Testing

Tests first cover fixed-L2 enforcement, common split identity, invalid candidate
rejection, deterministic candidate IDs, pairwise prediction-difference metrics,
immutable persistence, CLI parsing, compact output, and the absence of
direction/trading fields. Focused tests precede the full formatting and test
suite. Existing PathRisk-v1 runtime behavior must remain unchanged.
