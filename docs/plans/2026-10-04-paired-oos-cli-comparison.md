# Paired OOS CLI Comparison Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Restore the approved compact joint CLI style and show each frozen final prediction beside its actual settlement, with original-versus-enhanced outcome comparison.

**Architecture:** Display projects the existing `Prediction`, sealed candidate JSON and `Settlement`, joined by event/window/target identity. Default output is a compact prediction and settlement card; `--verbose` retains the existing wall/trade evidence panel. No inference, scoring, schema, stored samples, run identity, or execution authority changes. Current uncommitted work is preserved in place; no commit/push or live process operation is authorized.

**Tech Stack:** Rust, serde_json, clap, existing Bash launcher and Python launcher regression tests.

---

### Task 1: Projection and comparison

Files: `crates/trading-research/src/joint_microstructure_rebuild/live_wall_display.rs`, `crates/trading-research/src/fixed_joint_oos_display.rs`.

1. Add failing tests for final DOWN vs original UP against actual DOWN; inverse harm; missing/mismatched candidate; missing settlement price; flat, tied and absent saved direction. Test compact prediction excludes wall detail, verbose preserves it, and rendering leaves input unchanged.
2. Run `cargo test -p trading-research --lib compact_` and the new settlement tests, confirm expected failures before implementation.
3. Add pure renderers. Project final direction from saved `decision.direction`; use the existing original probability display label. Fail closed on mismatched joins. Flat or unavailable evidence is not a miss. Render the stored strike/settlement price, not the price at prediction time.
4. Render paired aggregate report without recalculating metrics; preserve binary repair/harm score semantics and label them. Re-run display tests.

### Task 2: CLI wiring and verbosity

Files: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`, `scripts/start_fixed_joint_probability_live.sh`, `scripts/tests/test_fixed_joint_probability_live.py`.

1. Add failing tests for default compact mode, opt-in `--verbose`, launcher discoverability/argument forwarding, and paired settlement renderer wiring.
2. Connect compact prediction/settlement/report functions; remove raw `Some(true)` output. Keep single-row countdown and event-once emission counters. No-wall CLI stays compatible.
3. Accept/forward `--verbose` through the shared launcher; do not alter ownership/shutdown/readiness.
4. Run research library/binary tests and launcher tests, including Ctrl-C cleanup using test-owned mock processes only.

### Task 3: Verification and handoff

1. Run `cargo fmt --all -- --check`, `git diff --check`, `cargo check --workspace --all-targets`, affected package tests and `bash -n`.
2. Run workspace tests with explicit acknowledgement of the three previously stalled archive/lsof tests if excluded; never claim an unqualified full pass.
3. Build `cargo build --release -p trading-research --bin fixed_joint_probability_oos`; verify `--help` and frozen artifact `--validate-only` without collecting live data.
4. Request independent read-only code review and address findings. Record actual verification results. Do not restart the user's collector; hand off the unchanged launcher/default v6 path and optional verbosity flag.

## Execution evidence

- Added tests first. Observed five expected display failures (including the wrong original direction being used for final comparison), plus missing `--verbose` help/argument support. After implementation, all 11 wall display tests passed.
- `cargo test -p trading-research --lib --bin fixed_joint_probability_oos --quiet`: 313 library tests and one CLI argument test passed.
- `python3 -m unittest scripts.tests.test_fixed_joint_probability_live`: 16 passed. This uses mock processes, not a live collector; concurrent mock drains completed in approximately 4.0 seconds.
- `cargo fmt --all -- --check`, `git diff --check`, `bash -n`, and `cargo check --workspace --all-targets`: passed.
- Independent read-only review found no scoped substantive issues. Checked final-versus-original direction, joins, absent candidates, neutral/flat/unavailable cases, event-once output and verbosity forwarding.
- Frozen wall artifact SHA-256 remains `3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a`. No score calculation, inference, persisted prediction/settlement schema or identity changed. Default v6 output and existing samples remain in place.
- Workspace test attempt (with the three previously stalled archive tests excluded) stopped at unchanged `trading-infra/tests/observability_protocol.rs:729`: `compute_guard_persists_structured_events_and_flushes_on_drop` expected one `test.duplicate` event but observed two. An isolated `--exact --test-threads=1` rerun also failed with the same assertion. This test uses a 10ms aggregation window; timing is a hypothesis, not an established cause. No observability implementation or tests were modified. Full workspace green is **not** claimed.
- Release OOS binary built successfully. No live collection, replay, shutdown, restart, commit, push, or data migration was performed for this display change.
- Release binary SHA-256: `19235f582892dbe5aca3ba65b08669117faf3d1ec7082a7040bc07a1ad6803fc`. Binary and launcher `--help` both expose `--verbose`; release `--verbose --validate-only` passed against the original and frozen wall artifacts. Final format/diff checks passed.
