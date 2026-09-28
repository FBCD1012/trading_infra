# Failed-Retest V6 History Bootstrap Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Recompute usable historical Failed-Retest samples with V6 logic and show historical replay and live Future OOS progress separately in the CLI.

**Architecture:** A standalone research replayer consumes immutable/snapshotted aggTrade facts and writes a provenance-separated V6 historical ledger. The live OOS process reads only the historical report for display while continuing to write its own V6 ledger.

**Tech Stack:** Rust, serde/JSONL, CSV line parsing, existing Failed-Retest V6 state machine and ledger, shell launcher contract tests.

---

### Task 1: Define provenance and progress contracts

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

1. Add failing tests for a historical replay manifest and separate historical/live progress bars.
2. Run focused tests and confirm the new fields/output are absent.
3. Add the minimal serializable manifest and progress fields.
4. Run focused tests until green.

### Task 2: Add deterministic V6 historical replay

**Files:**
- Create: `crates/trading-research/src/bin/replay_failed_retest_v6.rs`
- Modify: `crates/trading-research/Cargo.toml` only if explicit binary registration is required.

1. Add tests using a small synthetic exact-trade CSV fixture.
2. Verify failure before implementation.
3. Stream exact trades in causal order, run V6 seed/transition/settlement logic, and publish the ledger/report/manifest only on complete success.
4. Verify determinism, sequence rejection, and historical provenance.

### Task 3: Wire the live CLI and launcher

**Files:**
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/tests/test_shock_candidate_oos_live.sh`

1. Add failing argument/render/launcher tests.
2. Load the historical report read-only and populate separate CLI counters.
3. Make the launcher build/update the historical V6 snapshot before starting live V6, while leaving V5 untouched.
4. Run launcher contract and shell syntax tests.

### Task 4: Verify

1. Run `cargo fmt --all`.
2. Run focused library and binary tests.
3. Run `cargo check --workspace`.
4. Build the release binaries and execute validate-only.
5. Run the historical replay against the latest local snapshot and report accepted/rejected counts without starting or stopping the current live process.
