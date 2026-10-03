# Joint cross-date validation implementation plan

**Goal:** Execute the approved expanding-date evaluation without changing frozen base models or production.
**Architecture:** Reuse the current research trainer and its preregistered search/calibration grid. Supply validated chronological daily folds rather than row-percentile splits. Save immutable per-fold models/predictions and a pooled/per-day paired report.
**Tech Stack:** Rust, existing serde/chrono and research modules.

1. Add failing tests in `joint_microstructure_rebuild/splits.rs`: calendar-day separation, boundary-label purge, unique test assignment, explicit insufficient-day skips. UTC day basis; train all days before day D-2, tune D-2, calibrate D-1, test D. Minimum120/40/30/20 rows respectively; three training dates. Missing days never substituted with future data.
2. Implement daily folds, validate indices/order/target separation; run `cargo test -p trading-research --lib joint_microstructure_rebuild`.
3. Refactor `runner.rs` to accept internal explicit splits while preserving ordinary train behavior; add `cross-date` CLI, immutable protocol/fold artifacts, per-day metrics and pooled predictions. Never retune using test outcomes.
4. Run the existing608-row frozen dataset, independently recompute results, report skipped dates, pooled vs daily AUC distinction, repair/harm and adverse dates. Historical inspected dates are not fresh Future OOS; overlap with previously inspected tail disclosed.
5. Verify research tests, all-targets check, formatting and diff. No collector changes, deployment, merge or push.
