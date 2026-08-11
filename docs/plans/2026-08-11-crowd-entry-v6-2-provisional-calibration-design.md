# Crowd Entry v6.2 Provisional Calibration Design

## Goal

Build and evaluate a research-only Crowd Entry joint-path v6.2 candidate from the fresh lifecycle-aware dataset, using nested time-ordered calibration and fail-closed acceptance. The run must not overwrite the configured artifact, change strategy behavior, or enable Paper/Live execution.

## Current Evidence

- The active v6.2 collection has fresh side-specific cancellation/refill lifecycle fields with real variance.
- The state log contains tens of thousands of observations and the markout log contains thousands of ten-minute labels, but those labels overlap heavily.
- The currently observed ten-minute label span is only about 4.86 hours, with an upper bound of roughly 30 strictly non-overlapping ten-minute windows.
- Current online v6.2 predictions and paired v5/v6.2 settlements are both zero because the configured artifact still uses the rejected `crowd_entry_joint_path_mc.v6` protocol.
- Existing formal v5 probabilities do not beat the 0.25 Brier baseline reliably.

This is enough for an initial calibration experiment, not enough for a release claim.

## Approaches Considered

### Selected: isolated v6.2 research candidate

Take an immutable prefix snapshot of the fresh state, markout, and v5 comparison inputs. Run the existing purged walk-forward trainer and nested prior-only calibration selector. Write the candidate, report, and any conditionally accepted artifact into a timestamped research directory rather than the configured runtime artifact path.

Advantages:

- Uses the current v6.2 feature contract and causal lifecycle fields.
- Preserves strict time ordering and the ten-minute purge.
- Compares Identity, ridge Platt, and ridge Beta calibration using inner OOS evidence.
- Retains Identity when fitted calibration fails to improve both Brier and Log Loss.
- Cannot silently replace the runtime model.

### Rejected: recalibrate v5 only

This is faster, but it cannot repair weak directional information in the v5 order-flow simulation. It risks producing smoother-looking probabilities without a better v6.2 path model.

### Rejected: patch or rename the old v6 artifact

The old artifact has the wrong protocol and was trained without the current side-specific lifecycle fields. Renaming it would create false provenance and must remain forbidden.

## Data Snapshot

The calibration run will create a timestamped directory under:

`artifacts/research_runs/crowd_entry_v6_2_provisional_calibration_<timestamp>/`

It will contain immutable copies of:

- `logs/microstructure_state_samples_v4.csv`
- `logs/microstructure_markouts_v4.csv`
- `logs/crowd_entry_v6_2_clean/signal_monte_carlo_settlements_v1.csv`

The snapshot is a consistent usable prefix, not a coordinated stop-the-world copy. State rows are copied before markouts; the dataset join must ignore any markout whose state is absent. Every copied CSV must parse with a single schema width, and SHA-256 hashes must be recorded before training.

The live collectors remain running. No runtime log is moved, truncated, or rewritten.

## Training and Calibration

Use the existing `crowd-entry-joint-path build` pipeline with:

- protocol `crowd_entry_joint_path_mc.v6.2`;
- 22 selected training features, including the four side-specific lifecycle shares;
- four purged walk-forward folds;
- a 600-second purge;
- 20,000 Monte Carlo paths;
- nested prior-fold calibration selection;
- ridge-regularized Platt and Beta candidates;
- Identity as the fail-closed default;
- minimum material improvement of 0.001 on both Brier and Log Loss.

The runtime promotion path passed to the command must point inside the research run directory. Even an internally accepted result is only an experimental artifact until the separate shadow gates are satisfied.

## Acceptance and Failure Handling

The run produces evidence even when calibration is rejected. A fitted transform is not accepted unless it:

- is trained only on earlier folds;
- improves OOS Brier versus the raw v6.2 probability;
- improves OOS Log Loss versus the raw v6.2 probability;
- beats the 0.25 Brier baseline;
- beats same-timestamp v5 on both metrics when paired comparison is available;
- has complete provenance and a runtime-valid v6.2 structure.

For this provisional run, passing those internal gates does not authorize production use. Missing v5 alignment, insufficient folds, incomplete OOS predictions, or any metric regression leaves the calibration rejected or Identity-only.

## Outputs and Handoff

The research directory will contain:

- immutable input snapshots and hashes;
- `joint_path_v6_2_candidate.json`;
- `joint_path_v6_2_training_report.json`;
- `joint_path_v6_2_accepted_for_research_only.json` only if the trainer's internal gates pass;
- a concise verification summary describing sample coverage, calibration selection, OOS metrics, blockers, and the next shadow-sampling action.

No configuration or strategy code changes are part of this run. Loading the candidate into Crowd Entry shadow mode is a separate decision after reviewing the report.

