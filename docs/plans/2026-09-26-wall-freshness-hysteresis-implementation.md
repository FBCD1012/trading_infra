# Wall Freshness Hysteresis Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent sub-three-second Wall V2 source staleness from restarting the 30-second warmup while continuing to reject every stale sample.

**Architecture:** Keep current freshness admission strict and add a bounded internal-state retention interval inside the runtime-owned Wall V2 engine. True sequence/reconnect failures remain hard resets; only freshness-only outages may preserve state briefly.

**Tech Stack:** Rust, serde configuration, Cargo unit tests.

---

### Task 1: Freeze the configuration contract

**Files:**
- Modify: `crates/trading-runtime/src/config/wall_v2.rs`
- Modify: `crates/trading-runtime/src/config/tests.rs`
- Modify: `config.yaml`

**Step 1: Write the failing tests**

Assert that `WallV2Config::default().freshness_state_retention_ms == 3000` and validation rejects a retention duration below `source_freshness_ms`.

**Step 2: Run tests to verify they fail**

Run: `cargo test -p trading-runtime config::tests::wall_v2_defaults_match_the_approved_deterministic_protocol -- --exact`

Expected: FAIL because the configuration field does not exist.

**Step 3: Implement the minimal configuration**

Add a serde-defaulted `freshness_state_retention_ms` field, a 3000ms default, validation, and the explicit sample configuration value.

**Step 4: Run the focused configuration tests**

Run: `cargo test -p trading-runtime config::tests::wall_v2 -- --nocapture`

Expected: PASS.

### Task 2: Preserve state only during bounded freshness outages

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/engine.rs`

**Step 1: Write the failing runtime tests**

Add one test proving that a warmed engine becomes unavailable during a 1194ms stale frame and immediately becomes warmed after freshness returns before 3000ms. Add a second test proving a stale interval reaching 3000ms forces full warmup after recovery.

**Step 2: Run tests to verify they fail**

Run the two exact test names with `cargo test -p trading-runtime liquidity_wall_v2::engine::tests::<name> -- --exact`.

Expected: the short-recovery test fails because current code clears `healthy_since_ms`; the hard-timeout test establishes the required boundary.

**Step 3: Implement the minimal state machine**

Carry the configured retention duration into `LiquidityWallV2EnginePolicy`. Track the start of freshness-only staleness, retain state while elapsed time is below the threshold, and execute the existing hard-clear behavior once the threshold is reached. Clear the transient state on recovery, sequence invalidation, and reconnect reset.

**Step 4: Run Wall V2 tests**

Run: `cargo test -p trading-runtime liquidity_wall_v2 -- --nocapture`

Expected: PASS.

### Task 3: Verify compatibility and formatting

**Files:**
- Verify only; no unrelated edits.

**Step 1: Format and inspect diff**

Run: `cargo fmt --all -- --check` and inspect `git diff --check`.

**Step 2: Run affected crate tests**

Run: `cargo test -p trading-runtime`.

Expected: PASS.

**Step 3: Run workspace checks**

Run: `cargo check --workspace --all-targets` followed by `cargo test --workspace`.

Expected: PASS, or report exact unrelated pre-existing failures without claiming completion.

