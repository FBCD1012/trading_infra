# Path Structure V1 Live Collection Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated, causal live recorder for M2/M3 path-structure observations, one-second trajectories, and deterministic settlement labels without training or changing existing models.

**Architecture:** Put pure contracts and deterministic label derivation in `trading-core`, supported HTTP/state readers and durable ledgers in `trading-infra`, and the research lifecycle in `trading-research`. The recorder reuses running Liquidity and Path Risk producers, freezes phase facts at scheduled boundaries, records only post-freeze live trajectory points, and persists a separate immutable OOS identity.

**Tech Stack:** Rust, Serde, CSV ledgers, atomic JSON, Tokio/Reqwest-compatible existing infrastructure, Cargo workspace tests, shell launcher tests.

---

### Task 1: Define the causal contracts

**Files:**
- Create: `crates/trading-core/src/path_structure.rs`
- Modify: `crates/trading-core/src/lib.rs`
- Test: `crates/trading-core/tests/path_structure_contract.rs`

1. Write failing serialization and validation tests for phase observations, one-second trajectory points, label policy and settlements.
2. Run `cargo test -p trading-core --test path_structure_contract` and verify failure because the module is absent.
3. Implement V1 enums/structs with `deny_unknown_fields`, finite-number checks, M2/M3 scheduled-time checks, ten-minute identity and `actionable=false`.
4. Re-run the focused test and require PASS.
5. Commit `feat: define path structure live contracts`.

### Task 2: Implement deterministic path labels

**Files:**
- Modify: `crates/trading-core/src/path_structure.rs`
- Test: `crates/trading-core/tests/path_structure_labels.rs`

1. Write failing tests for one-sided up/down, two-sided, first-touch tie, strike crossing, repeated crossing, spike-reclaim, flat settlement and incomplete trajectories.
2. Run the focused test and verify expected assertion failures.
3. Implement a pure `derive_path_structure_labels` function using only ordered valid trajectory points and a versioned label policy.
4. Require deterministic output under exact replay and reject duplicate/out-of-order seconds.
5. Run both core path-structure tests and commit `feat: derive deterministic path structure labels`.

### Task 3: Add supported upstream readers

**Files:**
- Create: `crates/trading-infra/src/path_structure_sources.rs`
- Modify: `crates/trading-infra/src/lib.rs`
- Test: `crates/trading-infra/tests/path_structure_sources.rs`

1. Write failing local-server tests for Liquidity snapshot/events and Path Risk V2 state parsing, freshness, source identity and unavailable responses.
2. Verify RED with `cargo test -p trading-infra --test path_structure_sources`.
3. Implement read-only clients using existing HTTP and atomic JSON facilities; do not import runtime or research.
4. Verify GREEN, including stale and malformed-source rejection.
5. Commit `feat: read path structure live sources`.

### Task 4: Build the recorder lifecycle

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_structure/mod.rs`
- Create: `crates/trading-research/src/ten_minute_path_structure/recorder.rs`
- Create: `crates/trading-research/src/ten_minute_path_structure/report.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `tests/ten_minute_path_structure_recorder.rs`

1. Write failing tests for M2/M3 scheduled freeze, no late backfill, one point per second, settlement at T0+600, restart recovery and idempotency.
2. Verify RED with `cargo test --test ten_minute_path_structure_recorder`.
3. Implement the minimal state machine: awaiting phase, frozen, recording, pending settlement, settled, unavailable.
4. Persist observations, trajectories and settlements with existing managed CSV and atomic JSON utilities.
5. Verify GREEN and commit `feat: record live path structure lifecycle`.

### Task 5: Preserve feature causality and quality metadata

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_structure/recorder.rs`
- Test: `tests/ten_minute_path_structure_causality.rs`

1. Write failing tests proving no post-observation trade enters 10/30/60/120-second summaries, M2 delta fields remain missing, M3 deltas use only frozen M2, and gaps make labels non-trainable.
2. Verify RED.
3. Implement bounded as-of aggregation and explicit quality/withheld fields without zero imputation.
4. Verify focused recorder and causality tests.
5. Commit `feat: enforce path structure feature causality`.

### Task 6: Add CLI and single-purpose launcher

**Files:**
- Create: `crates/trading-research/src/bin/ten_minute_path_structure_oos.rs`
- Create: `scripts/start_ten_minute_path_structure_oos.sh`
- Create: `scripts/lib/ten_minute_path_structure_dashboard.py`
- Create: `scripts/tests/test_start_ten_minute_path_structure_oos.sh`
- Test: `tests/ten_minute_path_structure_cli.rs`

1. Write failing CLI/help, single-instance, compact-renderer, Ctrl-C and ownership tests.
2. Verify RED with the focused Rust and shell tests.
3. Implement a prebuilt-binary launcher that reuses but never starts/stops Liquidity and Path Risk.
4. Display freeze, settlement and deduplicated cumulative progress only.
5. Run `bash -n` and focused tests; commit `feat: launch path structure live oos`.

### Task 7: Add reporting and future-training audit fields

**Files:**
- Modify: `crates/trading-research/src/ten_minute_path_structure/report.rs`
- Test: `tests/ten_minute_path_structure_report.rs`

1. Write failing tests for theoretical-window coverage, phase counts, quality rejection reasons, regime counts and rare-class counts.
2. Verify RED.
3. Implement the report without probability or trading metrics.
4. Verify GREEN and commit `feat: report path structure sample coverage`.

### Task 8: Regression and documentation

**Files:**
- Modify: `README.md`
- Modify: `docs/plans/2026-09-02-path-structure-live-collection-design.md`

1. Add the isolated launch command, output directory and explicit no-training/no-wall limitation.
2. Run `cargo fmt --check`.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets`.
5. Run all affected shell launcher tests and `bash -n scripts/start_ten_minute_path_structure_oos.sh`.
6. Confirm existing Path Risk and Joint Probability golden/state tests are unchanged.
7. Commit `docs: document path structure live collection`.

