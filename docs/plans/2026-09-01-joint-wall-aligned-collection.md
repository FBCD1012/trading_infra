# Joint Probability Wall-Aligned Collection Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Integrate the completed Wall V2 runtime into the current mainline and record Wall V2 facts beside M2/M3/PathRisk events without changing joint probability inference or CLI output.

**Architecture:** Keep Liquidity Runtime as the sole owner of Binance order-book state and Wall V2 lifecycle. Extend the joint research lifecycle with a separate versioned aligned-event ledger that references Wall V2 snapshots at M2 and M3 as-of times; preserve the current probability OOS as the frozen baseline.

**Tech Stack:** Rust workspace (`trading-core`, `trading-infra`, `trading-runtime`, `trading-research`), Bash launchers, serde JSON/CSV, gzip partition storage, SHA-256 manifests.

---

### Task 1: Freeze and archive the current baseline

**Files:**
- Create: `artifacts/research_archives/joint_wall_pre_v2_<timestamp>/MANIFEST.json`
- Create: `artifacts/research_archives/joint_wall_pre_v2_<timestamp>/SHA256SUMS`
- Preserve: `logs/ten_minute_joint_probability_future_oos_v1/`
- Preserve: `logs/ten_minute_joint_shadow_v1/`
- Preserve: `logs/ten_minute_joint_probability_upstream.log`
- Preserve: `logs/liquidity_wall_state.json`

**Steps:**

1. Resolve live owners and stop only the verified joint launcher tree during the cutover snapshot.
2. Record Git commit, model identity, row counts, time bounds, file sizes and mtimes.
3. Copy the small mutable joint/wall state files into the archive; reference immutable depth partitions by absolute path and manifest hash instead of duplicating them.
4. Generate SHA-256 checksums and verify every copied file.
5. Restart the unchanged baseline if integration is not performed immediately.

### Task 2: Integrate the completed Wall V2 commit series

**Files:**
- Integrate from: `codex/liquidity-wall-v2`
- Modify conflicts in: `crates/trading-core/`, `crates/trading-infra/`, `crates/trading-runtime/`, `config.yaml`
- Test: Wall V2 contract, topology, lifecycle, attribution, storage, API, runtime health and performance tests from the Wall V2 branch.

**Steps:**

1. Commit the existing joint runtime fixes as an independent rollback point.
2. Merge current main into `codex/liquidity-wall-v2` or replay the 25 Wall V2 commits onto a fresh integration branch.
3. Resolve conflicts by preserving current workspace boundaries and current joint runtime behavior.
4. Run focused Wall V2 tests and fixed-input performance regression.
5. Commit the Wall V2 integration independently.

### Task 3: Define the aligned collection contract

**Files:**
- Create: `crates/trading-core/src/ten_minute_joint_wall.rs`
- Modify: `crates/trading-core/src/lib.rs`
- Test: `crates/trading-core/tests/ten_minute_joint_wall_contract.rs`

**Steps:**

1. Write failing round-trip and validation tests for `JointWallAlignedEventV1`.
2. Require window identity, M2/M3 as-of timestamps, source observation IDs, Wall V2 status, facts and settlement.
3. Reject future observations, wrong-window observations, malformed probabilities and unknown schema versions.
4. Preserve `Unavailable` and `Unresolved` as explicit states.
5. Run focused tests and commit.

### Task 4: Publish a non-blocking Wall V2 snapshot reader

**Files:**
- Modify: `crates/trading-infra/src/` Wall V2 API reader/storage modules
- Test: `crates/trading-infra/tests/ten_minute_wall_snapshot_reader.rs`

**Steps:**

1. Write failing tests for exact as-of selection and freshness rejection.
2. Implement a read-only snapshot accessor using the existing Wall V2 API/state artifact.
3. Return structured unavailable reasons without falling back to V1 wall state.
4. Prove the reader performs no Binance calls and takes no writer lock.
5. Run focused tests and commit.

### Task 5: Record Wall V2 at M2 and M3 in the joint lifecycle

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/contracts.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/runtime.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/persistence.rs`
- Test: `tests/ten_minute_joint_shadow_runtime.rs`
- Test: `tests/ten_minute_joint_wall_collection.rs`

**Steps:**

1. Write failing tests for M2/M3 wall alignment, missing wall tolerance and historical lifecycle freezing.
2. Add a separate `joint_wall_aligned_events_v1` ledger; do not change `JointProbabilityRowV1`.
3. Capture Wall V2 facts only when observation time is at or before the phase as-of time.
4. Persist unavailable/unresolved reasons instead of substituting zeros.
5. Confirm existing joint probability rows and fixed outputs are byte-identical.
6. Run focused tests and commit.

### Task 6: Keep the CLI unchanged

**Files:**
- Modify only if required: `scripts/start_ten_minute_joint_probability_live.sh`
- Test: `scripts/tests/test_start_ten_minute_joint_probability_live.py`
- Test: `tests/ten_minute_joint_probability_live_shadow.rs`

**Steps:**

1. Add a golden test asserting no wall terminology appears in stdout.
2. Ensure the single launcher starts/reuses the Wall V2-capable Liquidity Runtime.
3. Route Wall collection diagnostics to the upstream log/health artifact only.
4. Verify CLI still prints only window, joint prediction, settlement and accumulated quality.
5. Run launcher tests and commit.

### Task 7: Full verification and dry-run

**Files:**
- Create: `artifacts/research_runs/joint_wall_aligned_collection_<timestamp>/verification_report.json`

**Steps:**

1. Run `cargo fmt --check`.
2. Run focused core/infra/runtime/research tests.
3. Run `cargo check --workspace --all-targets`.
4. Run `cargo test --workspace --all-targets`.
5. Build release runtime and research binaries.
6. Start research-only dry-run and cover at least 12 ten-minute windows.
7. Verify no probability difference, no schema mixing, no duplicate events, no stale-wall fallback and no CLI wall output.
8. Record row counts, missingness and Wall V2 state distribution; do not train or promote a model.

