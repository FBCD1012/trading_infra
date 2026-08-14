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

## 2026-08-14 Real-Data Sweep Evidence

The immutable sweep is stored at
`artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1/`. Its sweep identity
is `sha256:c3adf7ca2b532a59e3a9194ec58c3b45202e3b074d5a28b8fcaa3361434aca44`,
the source identity is
`sha256:07529c23c50f4d97eb531ae49777240bf4ebc0e306423adcd4c59edf32b43076`,
and the cutoff is `1786712400000`. The 120-second phase contains
253/89/98 training/selection/holdout rows; the 180-second phase contains
236/88/94 rows.

| L2 | 120s Pinball / baseline | Improvement | 120s first-side LogLoss / baseline | 180s Pinball / baseline | Improvement | 180s first-side LogLoss / baseline |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.1 | 1.610934 / 1.615529 | +0.284% | 1.087098 / 1.086827 | 1.307977 / 1.310227 | +0.172% | 1.039172 / 1.040721 |
| 0.3 | 1.612507 / 1.615529 | +0.187% | 1.086914 / 1.086827 | 1.308011 / 1.310227 | +0.169% | 1.037548 / 1.040721 |
| 1.0 | 1.614374 / 1.615529 | +0.072% | 1.087417 / 1.086827 | 1.308672 / 1.310227 | +0.119% | 1.037846 / 1.040721 |
| 3.0 | 1.615086 / 1.615529 | +0.027% | 1.087432 / 1.086827 | 1.309560 / 1.310227 | +0.051% | 1.039225 / 1.040721 |

L2=0.1 has the best excursion Pinball loss in both phases, while L2=0.3 has
the best 180-second first-side LogLoss. Every candidate is
`research_rejected`, however, because its 120-second first-side LogLoss is
worse than the phase baseline. Pairwise mean absolute excursion-quantile
differences range from only 0.028810 to 0.208183 bps, so the variants are not
materially independent models. Under the predeclared selection rule, none is
added to the active future OOS runtime.
