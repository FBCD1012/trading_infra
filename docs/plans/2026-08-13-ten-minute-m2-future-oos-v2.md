# Ten-Minute M2/M3 Future OOS v2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Correct the M2 settlement-lag protocol, freeze corrected v2 candidates, and add a restart-safe standalone future-OOS collector that never changes trading execution.

**Architecture:** Extend the isolated `research::ten_minute_m2` package. Dataset v2 records explicit causal tolerances and aligns its settlement gate with the 5,000-millisecond producer contract; a separate future-OOS state engine loads frozen models, scores strictly post-cutoff rows once, and atomically persists events and metrics. The CLI and a small supervisor script expose init/update/status without importing the model into Alpha, Paper, Live, or Crowd Entry.

**Tech Stack:** Rust, Clap, Serde JSON, append-only CSV, durable atomic JSON storage, filesystem lock, Bash, Cargo tests.

---

### Task 1: Correct and version the settlement protocol

**Files:**
- Modify: `src/research/ten_minute_m2/dataset.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Test: `tests/ten_minute_m2_dataset.rs`
- Test: `src/main/tests.rs`

**Step 1: Write the failing dataset tests**

Add a fixture with `timely=true` and `lag_ms=1289`. Assert the default dataset
accepts it, while an explicit 1,000-millisecond configuration rejects it. Also
assert the manifest records settlement-lag, snapshot-age, and M0-anchor-delay
tolerances and uses the v2 dataset schema.

**Step 2: Verify RED**

Run: `cargo test --test ten_minute_m2_dataset -- --nocapture`

Expected: the 1,289-millisecond row is rejected and tolerance provenance is
absent.

**Step 3: Implement the minimal protocol correction**

Set the M2 default to 5,000 milliseconds, retain the double requirement of
`timely=true` and a non-negative lag inside the explicit limit, add serialized
tolerance provenance, and version the dataset schema/cohort. Add
`--max-markout-lag-ms` to `ten-minute-m2 dataset` with a 5,000 default and pass
it into `M2DatasetConfig`.

**Step 4: Verify GREEN**

Run: `cargo test --test ten_minute_m2_dataset -- --nocapture`

Run: `cargo test main::tests::parses_ten_minute_m2 -- --nocapture`

Expected: all focused tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/dataset.rs src/research/ten_minute_m2/mod.rs src/main/cli.rs src/main/dispatch.rs tests/ten_minute_m2_dataset.rs src/main/tests.rs
git commit -m "fix: align M2 settlement protocol"
```

### Task 2: Define future-OOS state, event, and report contracts

**Files:**
- Create: `src/research/ten_minute_m2/future_oos.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m2_future_oos.rs`

**Step 1: Write failing contract tests**

Specify versioned identity, requirements, event, state, metric, bootstrap,
coverage, report, and readiness structures. Assert identity includes all model
versions and hashes, the common cutoff, source paths, dataset protocol, and
requirements. Assert every state/report remains `actionable=false`.

**Step 2: Verify RED**

Run: `cargo test --test ten_minute_m2_future_oos -- --nocapture`

Expected: compilation fails because the future-OOS API is missing.

**Step 3: Implement minimal contracts and initialization**

Load and validate all three frozen candidates, require unique candidates and a
common corrected protocol/cutoff, derive a stable identity hash, reject a
non-empty output directory, create an empty append-only event file plus atomic
state/report files, and persist the frozen requirements.

**Step 4: Verify GREEN**

Run: `cargo test --test ten_minute_m2_future_oos -- --nocapture`

Expected: initialization and identity tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/future_oos.rs src/research/ten_minute_m2/mod.rs tests/ten_minute_m2_future_oos.rs
git commit -m "feat: define M2 future OOS state"
```

### Task 3: Implement strict future admission and idempotent scoring

**Files:**
- Modify: `src/research/ten_minute_m2/future_oos.rs`
- Test: `tests/ten_minute_m2_future_oos.rs`

**Step 1: Write failing update tests**

Use small frozen models and datasets containing pre-cutoff, at-cutoff, and
post-cutoff rows. Assert only strictly future rows are admitted, each candidate
scores only its phase, model inference is deterministic, repeated updates add
zero duplicates, and mismatched model/protocol/cutoff identities fail closed.

**Step 2: Verify RED**

Run: `cargo test --test ten_minute_m2_future_oos strict_future -- --nocapture`

Expected: update API is absent.

**Step 3: Implement minimal update engine**

Build the current causal dataset with the frozen v2 tolerances, filter both
observation and target timestamps strictly beyond the frozen cutoff, use
`predict_m2_probability`, deduplicate on candidate plus event cluster, append
new event rows, and atomically checkpoint state after the append succeeds.
Guard the update with an exclusive lock.

**Step 4: Verify GREEN**

Run: `cargo test --test ten_minute_m2_future_oos -- --nocapture`

Expected: strict-future, idempotency, and fail-closed tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/future_oos.rs tests/ten_minute_m2_future_oos.rs
git commit -m "feat: score sealed M2 future OOS events"
```

### Task 4: Add probability metrics and release gates

**Files:**
- Modify: `src/research/ten_minute_m2/future_oos.rs`
- Reuse: `src/research/ten_minute_m2/metrics.rs`
- Test: `tests/ten_minute_m2_future_oos.rs`

**Step 1: Write failing report tests**

Assert hand-calculated Brier, Log Loss, AUC, ECE, calibration intercept/slope,
high-confidence count/error, fixed-half and frozen-rate comparisons, session
and volatility counts, deterministic block-bootstrap intervals, and every hard
gate from the design.

**Step 2: Verify RED**

Run: `cargo test --test ten_minute_m2_future_oos report -- --nocapture`

Expected: report generation is absent or incomplete.

**Step 3: Implement report generation**

Compute per-candidate metrics from admitted events only. Use the original
training label rate as the frozen constant baseline. Persist explicit blockers
and readiness, but keep `actionable=false` even after research gates pass.

**Step 4: Verify GREEN**

Run: `cargo test --test ten_minute_m2_future_oos -- --nocapture`

Expected: metric and gate tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/future_oos.rs tests/ten_minute_m2_future_oos.rs
git commit -m "feat: report M2 future OOS quality"
```

### Task 5: Expose init, update, and status commands

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Test: `tests/ten_minute_m2_cli.rs`

**Step 1: Write failing CLI tests**

Define `ten-minute-m2 oos init`, `update`, and `status`. Assert required model,
source, and output paths; concise Chinese status wording; separate per-candidate
sample counts and metrics; explicit blockers; and `研究验证·不可执行`.

**Step 2: Verify RED**

Run: `cargo test ten_minute_m2_oos -- --nocapture`

Expected: parser/process tests fail because the subcommands are absent.

**Step 3: Implement CLI dispatch**

Wire the commands to the future-OOS module. Keep status read-only, update free
of training, and all outputs explicit about the frozen cutoff and zero/live OOS
counts.

**Step 4: Verify GREEN**

Run: `cargo test ten_minute_m2_oos -- --nocapture`

Expected: all focused CLI tests pass.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m2_cli.rs
git commit -m "feat: add M2 future OOS CLI"
```

### Task 6: Add the one-command supervisor

**Files:**
- Create: `scripts/start_ten_minute_m2_future_oos.sh`
- Test: `tests/start_services_script.rs`

**Step 1: Write failing script contract tests**

Assert the script uses a prebuilt binary, explicit markout/microstructure/model
and output paths, positive interval validation, one update and status per loop,
single-signal shutdown, `--once`, and no build/train invocation.

**Step 2: Verify RED**

Run: `cargo test --test start_services_script ten_minute_m2 -- --nocapture`

Expected: the script is missing.

**Step 3: Implement the launcher**

Follow the established Lead5m supervisor lifecycle. Do not start or stop the
main trading stack, and do not hide child failures behind automatic restart.

**Step 4: Verify GREEN and syntax**

Run: `cargo test --test start_services_script ten_minute_m2 -- --nocapture`

Run: `bash -n scripts/start_ten_minute_m2_future_oos.sh`

Expected: tests and syntax check pass.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_m2_future_oos.sh tests/start_services_script.rs
git commit -m "feat: supervise M2 future OOS collection"
```

### Task 7: Freeze corrected v2 and initialize OOS

**Files:**
- Create at runtime: `artifacts/research_runs/ten_minute_m2_v2_20260813/*`
- Create at runtime: `/Users/dongqing/trading_system/logs/ten_minute_m2_future_oos_v2/*`
- Modify: `docs/plans/2026-08-13-ten-minute-m2-future-oos-v2-design.md`

**Step 1: Snapshot active inputs**

Copy the current markout and microstructure logs into a versioned immutable
research directory and record hashes. Do not truncate or rotate active logs.

**Step 2: Build and train v2**

Run `ten-minute-m2 dataset` with the explicit 5,000-millisecond settlement gate
and train all three candidates into a new output directory.

Expected: corrected accepted-event counts and v2 model identities are written;
v1 artifacts remain unchanged.

**Step 3: Initialize and update future OOS once**

Run `ten-minute-m2 oos init`, then `update`, then `status` against the active
logs.

Expected: zero or only strictly post-freeze events are admitted; no historical
event leaks into OOS.

**Step 4: Record exact results**

Append the commands, hashes, cutoff, corrected discovery counts, initial
metrics, OOS counts, and output paths to the design document.

**Step 5: Commit documentation only**

```bash
git add docs/plans/2026-08-13-ten-minute-m2-future-oos-v2-design.md
git commit -m "docs: record M2 v2 freeze"
```

### Task 8: Full verification

**Files:**
- Modify only files required by verified fixes.

**Step 1: Format and inspect whitespace**

Run: `cargo fmt --check`

Run: `git diff --check`

Expected: both exit zero.

**Step 2: Run focused tests**

Run: `cargo test ten_minute_m2 -- --nocapture`

Expected: all M2 tests pass.

**Step 3: Run the complete suite**

Run: `cargo test --quiet`

Expected: zero failures; ignored research tests are reported explicitly.

**Step 4: Verify execution isolation**

Run: `git diff main...HEAD -- src/alpha src/app config.yaml`

Expected: no Alpha, Paper, Live, Crowd Entry, or configuration behavior change.

**Step 5: Inspect branch state**

Run: `git status --short` and `git log --oneline main..HEAD`.

Expected: only planned code, tests, scripts, and documents are tracked;
generated artifacts remain ignored or outside the worktree.
