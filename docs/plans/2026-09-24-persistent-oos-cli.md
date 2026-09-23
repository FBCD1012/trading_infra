# Persistent Shock OOS CLI Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep the existing multi-lane Shock OOS CLI alive while the automatic quality supervisor blocks sample admission.

**Architecture:** The health supervisor remains the sole admission authority through its status file. The launcher starts and supervises the OOS renderer process independently of the gate phase, so quality failures freeze counters instead of removing the UI.

**Tech Stack:** Bash launcher, Rust contract tests, existing Rust OOS renderer and supervisor protocol.

---

### Task 1: Lock the process/display contract with a failing test

**Files:**
- Modify: `tests/start_services_script.rs`

**Step 1: Write the failing test**

Change the Shock OOS launcher contract to require a dedicated `start_oos` function, OOS restart supervision, and the absence of gate-driven OOS termination and `shock_oos_gate_line` rendering.

**Step 2: Run test to verify it fails**

Run:

```bash
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test --test start_services_script shock_oos_launcher_keeps_multilane_cli_alive_while_admission_is_closed -- --exact
```

Expected: FAIL because the launcher still stops OOS when `oos_should_run` is false.

### Task 2: Keep the OOS renderer alive independently of admission

**Files:**
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/lib/shock_oos_supervisor.sh`
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Implement minimal lifecycle change**

- Add `start_oos` and start it immediately after the supervisor.
- Remove gate-line terminal rendering and gate-driven OOS stop/start.
- Restart an unexpectedly exited OOS process with bounded backoff.
- Preserve cleanup order and status-file admission.
- Remove the unused `shock_oos_gate_line` shell helper.
- Restore four truthful 1,000-sample target bars while preserving qualified, trade-only, and quarantined counts.
- Render the same dashboard while admission is closed and poll only enough committed market state to keep the liveness spinner accurate.

**Step 2: Run focused tests**

Run:

```bash
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test --test start_services_script shock_oos_launcher_keeps_multilane_cli_alive_while_admission_is_closed -- --exact
bash scripts/tests/test_shock_candidate_oos_live.sh
bash -n scripts/start_shock_candidate_oos_live.sh scripts/lib/shock_oos_supervisor.sh
```

Expected: PASS.

### Task 3: Verify the unaffected quality gate and release artifacts

**Files:**
- No production changes expected.

**Step 1: Run affected Rust tests**

Run:

```bash
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test -p trading-research shock_candidate_oos
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test --test start_services_script
```

Expected: PASS.

**Step 2: Run workspace validation**

Run:

```bash
cargo fmt --all -- --check
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo check --workspace --all-targets
git diff --check
```

Expected: PASS.

**Step 3: Build the operator binaries**

Run:

```bash
cargo build --release -p trading_system --bin trading_system -p trading-infra --bin binance_rest_gateway -p trading-research --bin shock_candidate_oos --bin shock_oos_health_probe --bin replay_failed_retest_v6
```

Expected: PASS and all five binaries executable.
