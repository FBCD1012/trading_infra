# Joint Probability Only Dashboard Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add one command that starts or reuses the complete joint-probability dependency chain while displaying only the joint OOS lifecycle.

**Architecture:** A new shell coordinator runs the existing supervised joint-live launcher in the background with output redirected to a dedicated log, waits for a fresh joint-shadow state, then runs the existing joint-probability OOS binary in the foreground. The Rust renderer is narrowed to the single joint probability lifecycle and remains a projection of persisted OOS state.

**Tech Stack:** Bash process supervision, Rust/Clap OOS CLI, Python unittest and shell launcher tests.

---

### Task 1: Freeze the probability-only display

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_probability/live_shadow.rs`
- Modify: `tests/ten_minute_joint_probability_live_shadow.rs`

**Step 1: Write the failing display test**

Create a settled OOS fixture and assert the renderer includes `[窗口]`, `[联合预测]`, `[结果结算]`, and `[累计质量]`. Assert it excludes `M2 UP`, `M3 UP`, `PathRisk`, and path quantiles.

**Step 2: Run the test to verify it fails**

Run: `cargo test --test ten_minute_joint_probability_live_shadow probability_only_renderer`

Expected: FAIL because the current renderer prints M2 and M3 probabilities and uses `[实时联合]`.

**Step 3: Implement the minimal renderer**

Render one window/countdown line, one frozen joint direction/probability line, optional settlement comparison, and cumulative quality. Keep identity and stale/waiting messages but do not render upstream component values.

**Step 4: Run the focused test**

Run: `cargo test --test ten_minute_joint_probability_live_shadow`

Expected: all joint OOS lifecycle tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/ten_minute_joint_probability/live_shadow.rs tests/ten_minute_joint_probability_live_shadow.rs
git commit -m "feat: render probability-only joint OOS"
```

### Task 2: Add the one-command supervised launcher

**Files:**
- Create: `scripts/start_ten_minute_joint_probability_live.sh`
- Create: `scripts/tests/test_start_ten_minute_joint_probability_live.py`
- Modify: `docs/operations/ten-minute-joint-probability-oos.md`

**Step 1: Write the failing launcher tests**

Use fixture launchers and binaries to prove the coordinator:

- redirects the full joint-live launcher to a background log;
- waits for a fresh `joint_shadow_state_v1.json`;
- passes explicit artifact/source/output paths to the foreground OOS launcher;
- does not expose upstream output on stdout;
- terminates the owned background launcher when the foreground exits or receives a signal.

**Step 2: Run the test to verify it fails**

Run: `python3 -m unittest scripts.tests.test_start_ten_minute_joint_probability_live`

Expected: FAIL because the launcher does not exist.

**Step 3: Implement the minimal coordinator**

Source `scripts/lib/process_tree.sh`, start `start_ten_minute_joint_live.sh` in the background with a dedicated log, wait with a bounded freshness timeout, then execute `start_ten_minute_joint_probability_oos.sh` in the foreground. Install EXIT/INT/TERM cleanup and stop only the background process tree owned by this coordinator.

**Step 4: Run focused verification**

Run:

```bash
python3 -m unittest scripts.tests.test_start_ten_minute_joint_probability_live
bash -n scripts/start_ten_minute_joint_probability_live.sh
cargo test --test ten_minute_joint_probability_live_shadow
```

Expected: all pass.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_joint_probability_live.sh scripts/tests/test_start_ten_minute_joint_probability_live.py docs/operations/ten-minute-joint-probability-oos.md
git commit -m "feat: add one-click joint probability dashboard"
```

### Task 3: Build and perform a real dry-run

**Files:**
- No schema or model changes.

**Step 1: Run final checks**

```bash
cargo fmt --check
cargo check -p trading-research --all-targets
cargo test -p trading-research --lib
cargo test --test ten_minute_joint_probability_live_shadow
python3 -m unittest scripts.tests.test_start_ten_minute_joint_probability_oos scripts.tests.test_start_ten_minute_joint_probability_live
bash -n scripts/start_ten_minute_joint_probability_oos.sh scripts/start_ten_minute_joint_probability_live.sh
git diff --check
```

**Step 2: Build the release binaries**

Run: `cargo build --release -p trading-research --bin ten_minute_joint_probability_oos --bin ten_minute_joint_shadow`

**Step 3: Validate one-command startup without enabling trading**

Run the new launcher with a bounded fixture or `--validate-only` mode. Confirm the foreground contains only joint OOS lifecycle lines and the upstream log contains the producer lifecycle.

**Step 4: Record the final command**

Document:

```bash
cd /Users/dongqing/trading_system/.worktrees/ten-minute-joint-shadow-v1
bash scripts/start_ten_minute_joint_probability_live.sh
```
