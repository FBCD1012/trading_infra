# Enable Failed-Retest V4 Collection Design

## Decision

Enable the existing failed-retest V4 sidecar with a frozen, prior-only bootstrap threshold artifact. The artifact is a state-collection protocol, not a probability model and not evidence of alpha.

## Training source

Use the immutable exact-local absorption dataset ending before the new Future OOS collection starts. Admit only rows whose trade frontier is complete, source is fresh, depth sequence is continuous, and five-second scale facts are finite. The freeze process records the dataset and manifest SHA-256 hashes, trainer build SHA, admitted row count, training cutoff, and fit policy.

## Threshold policy

Derive material attack size, trade count, displacement and paired-wave ratios from frozen empirical quantiles. Fixed temporal limits are protocol limits tied to the available 1/3/5/8/13/21/30/60-second feature grid, not optimized against future ten-minute outcomes. No settlement label is read by the freezer.

## Runtime

The managed launcher validates the threshold artifact, passes both V4 arguments, and writes the V4 ledger to `logs/shock_candidate_future_oos_v4`. Existing V3 observations and settlements remain in `logs/shock_candidate_future_oos_v3` and are never reinterpreted as V4.

The third CLI bar counts distinct V4 episode IDs with at least one successful ten-minute checkpoint settlement.

## Authority

All outputs remain `RESEARCH ONLY · NO TRADE`, uncalibrated, non-actionable, and not release-ready.
