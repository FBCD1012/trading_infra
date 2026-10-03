# Fixed-target joint enhancement: intake checkpoint

## Scope

Implement the approved M2/M3 + Path + trade + Wall nonlinear fusion route, NOT decision-time-plus-ten-minutes rolling labels. Work is isolated in `joint-wall-trade-rebuild`, based on main commit `64dd6fae6137cf98a04d08e3e06adfc36f6e4a0b`. The older research worktree's unfinished rolling adapter is untouched. No collector, runtime default or frozen model was changed.

## Implemented in this batch

- Rust source-ledger CLI: `audit_joint_microstructure_sources`.
- Snapshot schema/identity/phase checks; future base cutoff, absent/degraded/future Wall and late observation rejection.
- Full-payload duplicate/conflict detection, with conflicting identities excluded from candidate counts.
- Explicit fixed T0+600 dataset shape checks; current extractor is a paired full-evidence experiment, not a missing-Wall fallback.
- Named direct-feature projections: 17 base fields, 54 trade fields, 60 Wall fields (131 combined). The old expert-probability compression is not used. No response-efficiency division by near-zero pressure is introduced.
- Preregistered chronological 60/15/10/15 train/tuning/calibration/test partition, one row per window, with overlapping/equal boundary labels purged. This is a split primitive, not proof the reused tail is fresh OOS.
- 15 focused tests were observed failing before the corresponding implementations and then passing.

## Observed source inventory

Saved main-project artifact: `artifacts/research/joint_microstructure_rebuild_20261003_intake_v1/source_ledger.json`.

- v3 observations: 1,954 rows; no duplicate/conflicting event IDs found in this snapshot.
- 1,849 records pass initial snapshot checks, spanning 1,032 windows and 13 UTC dates.
- 817 windows have both phase-120 and phase-180 qualifying snapshots; 926 have phase-180 snapshots.
- 105 observations fail Wall schema/clock availability. 533 otherwise qualifying snapshots have neither active bid nor ask Wall; absence of an active wall is not automatically missing data.
- These are candidates, NOT 817 training-ready independent samples. Feature-value validation, base reconstruction, fixed labels and quality-selection joins remain.
- Existing verified fixed-target dataset: 373 windows. Its reported exclusions include 302 missing T0, 102 Raw Tape discontinuities, 101 stale trade cases and 95 missing phase observations. These are old dataset-build counts, not newly proven root causes.
- Existing 861-row local rolling dataset and 22,929-row public rolling dataset do not satisfy this fixed-target schema. Do not reuse their labels unchanged or classify the schema mismatch as data corruption.
- V6 checkpoints are event-state records, not interchangeable original-window phase rows. Their ledger counts are discovery counts, not training samples.

## Still required before training

1. Join candidate observations to rejections/quality decisions and verify feature-value semantics.
2. Reconstruct original T0 strike, phase prefixes/base predictions and original T0+600 labels. Public-history reconstruction and local durable evidence must retain separate provenance; do not assume archive event time equals local availability.
3. Cross-check reusable rolling inputs after relabeling rather than discarding them solely for differing schema.
4. Inspect relevant archived contents and record validated coverage; the ledger currently inventories archive paths only. A manual directory listing found older joint archives and a diagnostics archive with Wall lifecycle/topology files, not a ready-made compatible dataset.
5. Freeze a larger eligible dataset and its exclusion ledger before fitting the nonlinear estimator. No new estimator or training results have been produced in this batch.

## Safety

Source JSONL is read without mutation, each captured byte prefix is hashed, unfinished active-file tails are explicitly counted, and malformed complete records fail the audit. Inputs are captured file-by-file, not as a transactional snapshot. Outputs use a new immutable directory. Existing CSV/JSON/model/Raw Tape data is unchanged.

## Verification

- `cargo test -p trading-research --lib`: 223 passed, 0 failed (including 15 new tests).
- `cargo test --test architecture_boundaries`: 168 passed, 0 failed.
- `cargo check --workspace --all-targets`: passed.
- `cargo fmt --all --check` and `git diff --check`: passed.
- Full `cargo test --workspace`, estimator fitting and independent prediction-metric audit were not run in this intake batch.
