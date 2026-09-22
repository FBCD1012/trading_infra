# Historical Replay Infrastructure Implementation Plan

**Goal:** Reusable verified public historical inputs and causal frozen-model replay, initially BTCUSDT aggTrades and 1m candles.

**Architecture:** Infra owns verified bounded archive I/O and cache/provenance. Core owns normalized trade facts. Research owns event-time clock, prefix reconstruction, labels and paired frozen-model metrics. No changes to live services or existing archive readers. Archives do not prove receive time; no wall reconstruction or fill simulation.

**Tech Stack:** Rust, existing SHA256/serde/CSV contracts, bounded streaming unzip, existing logistic and Path inference.

## Task 1: Bounded streaming archive

Files: `crates/trading-infra/src/historical_data.rs`, `crates/trading-infra/src/lib.rs`, `crates/trading-infra/tests/historical_data.rs`.
Write failing tests for strict checksum, one safe CSV, line/expanded budgets and early consumer failure cleanup. Implement streaming callback reader without replacing 5MB legacy reader; always reap child. Add atomic cache download through official fixed URLs with bounded timeout, retries, download size and per-artifact locking. Never overwrite valid cache; no live REST budget consumption.

## Task 2: Trade contract

Files: `crates/trading-core/src/historical_market.rs`, `crates/trading-core/src/lib.rs`.
Test side, nonfinite amounts, timestamps, aggregate identity and underlying trade range. Implement parsed normalized aggregate facts; preserve aggregate counts separately from underlying execution counts. Validate monotonic IDs and nondecreasing times per source in Infra.

## Task 3: Research replay

Files: `crates/trading-research/src/historical_joint_replay.rs`, `crates/trading-research/src/lib.rs`, `crates/trading-research/src/bin/historical_joint_replay.rs`.
First inspect actual online second-bin rules; test prior-inclusive timestamp cutoff, no future features, missing history, stale points, source count/max size consistency and artifact cutoff. Reuse Core prefix_features, frozen M2/M3 and FrozenPath. Reject unmet contracts; never invent receive-time health. Preserve source/version/SHA and exact reconstruction tier. Keep all output immutable.

## Task 4: Validation

Run focused crate tests, format and architecture checks. Verify real Sep16 source checksum and run frozen replay only after training cutoffs. Compare M2, M3, no-path, original interaction and interaction-only candidate on identical windows; record refusal counts, feature identities, scores and per-event loss contributions. Historical event-time results are not prospective OOS and previously viewed periods remain exploratory. Original runtime executable and frozen model hashes must remain unchanged.

No commits, live promotion, restart or deletion in this task. Work in the existing workspace because the approved experiment and required untracked artifacts already reside here; preserve unrelated edits.
