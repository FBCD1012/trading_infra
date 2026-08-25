# Path Risk V2 Live OOS Launcher Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add one command that starts or reuses the Liquidity feature producer and then runs the existing Path Risk V2 Future OOS evaluator with owned-child cleanup.

**Architecture:** A new Bash wrapper composes the existing supervised Liquidity launcher and Path Risk V2 OOS launcher. It waits for the configured health endpoint before starting OOS, tracks whether it owns the backend, and only terminates processes it created.

**Tech Stack:** Bash 3.2, existing process-tree helpers, Rust integration tests.

---

### Task 1: Lock the launcher contract

**Files:**
- Modify: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

**Step 1: Write the failing test**

Add a test that requires `scripts/start_path_risk_v2_live_oos.sh` to:

- pass config and bind to `start_research_supervised.sh`;
- poll `/v1/liquidity/health`;
- invoke `start_ten_minute_path_risk_v2_future_oos.sh` only after health;
- source the shared process-tree lifecycle;
- distinguish an owned backend from a reused backend;
- expose the existing Path Risk OOS paths as explicit options.

**Step 2: Run test to verify it fails**

Run: `cargo test --test start_ten_minute_path_risk_v2_future_oos_script -- --nocapture`

Expected: FAIL because `scripts/start_path_risk_v2_live_oos.sh` does not exist.

### Task 2: Implement the thin wrapper

**Files:**
- Create: `scripts/start_path_risk_v2_live_oos.sh`

**Step 1: Write minimal implementation**

Parse `--config`, `--bind`, `--binary`, `--candidate-dir`, `--feature-tape`, `--settlement-tape`, `--output-dir`, `--interval-sec`, and `--startup-timeout-sec`. Reuse a healthy endpoint or launch the supervisor, wait for health, then run the existing OOS launcher in the foreground. Trap INT/TERM/EXIT and stop only an owned supervisor.

**Step 2: Verify focused tests**

Run: `bash -n scripts/start_path_risk_v2_live_oos.sh`

Run: `cargo test --test start_ten_minute_path_risk_v2_future_oos_script -- --nocapture`

Expected: PASS.

**Step 3: Commit**

```bash
git add scripts/start_path_risk_v2_live_oos.sh tests/start_ten_minute_path_risk_v2_future_oos_script.rs
git commit -m "feat(scripts): start Path Risk V2 live OOS pipeline"
```

### Task 3: Regression verification

**Files:**
- Verify only.

**Step 1: Run formatting and compile checks**

Run: `cargo fmt --check`

Run: `cargo check --workspace --all-targets`

**Step 2: Run launcher regression tests**

Run: `cargo test --test start_services_script --test start_ten_minute_path_risk_v2_future_oos_script`

**Step 3: Audit the final diff**

Run: `git diff --check`

Expected: all commands exit 0; existing research data remains untouched.

