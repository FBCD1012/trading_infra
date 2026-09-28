# Shock Candidate OOS Progress Bar Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the shock candidate Future OOS status with separate fixed-width flow and Wall-joint progress bars whose targets are 1000 valid settlements each.

**Architecture:** Keep rendering as a pure projection in `trading-research::shock_candidate_oos`; the binary remains responsible only for terminal refresh control. The renderer consumes authoritative ledger counts and never changes observation, trigger, settlement, or quality decisions.

**Tech Stack:** Rust, standard library terminal output, Cargo unit tests.

---

### Task 1: Define the progress-bar rendering contract

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

**Step 1: Replace the existing line snapshot assertion with failing tests**

Add tests that require:

```rust
assert_eq!(
    progress_line(&ProgressSnapshot {
        status: "COLLECTING".into(),
        observations: 211,
        settlements: 209,
        triggers: 4,
    }),
    "[██████░░░░░░░░░░░░░░░░░░░░░░] 209/1000 20.9% | 观察211 | 待结算2 | 触发4 | COLLECTING"
);
```

Add boundary assertions for zero settlements and more than 1000 settlements. Verify each bar contains exactly 28 cells and the output contains no terminal control characters.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test -p trading-research shock_candidate_oos::tests::cli_progress -- --nocapture
```

Expected: FAIL because `progress_line` still emits the old `[状态]` format.

**Step 3: Implement the minimal pure renderer**

Add constants for target `1000` and width `28`. Compute clamped filled cells, one-decimal percentage, and `observations.saturating_sub(settlements)`. Preserve the true settlement count after the target is exceeded.

**Step 4: Run the focused test and verify GREEN**

Run the same focused test. Expected: all progress renderer tests PASS.

### Task 2: Verify runtime integration and compatibility

**Files:**
- Verify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Verify: `scripts/start_shock_candidate_oos_live.sh`

**Step 1: Confirm the binary continues to own ANSI refresh only**

Check that interactive output still wraps the pure line with `\r\x1b[2K`, while non-interactive output receives no ANSI control codes.

**Step 2: Run the complete component tests**

```bash
cargo test -p trading-research shock_candidate_oos -- --nocapture
```

Expected: PASS.

**Step 3: Build the release binaries used by the launcher**

```bash
cargo build --release -p trading-research --bin shock_candidate_oos
```

Expected: successful optimized build.

**Step 4: Validate the launcher without starting live collection**

```bash
target/release/shock_candidate_oos \
  --artifact artifacts/research_runs/shock_response_exhaustion_20260618_0916_03/frozen_exhaustion_candidate_v2.json \
  --output-dir logs/shock_candidate_future_oos_v2 \
  --validate-only
```

Expected: frozen candidate validation succeeds and no runtime lock is acquired.

### Task 3: Review the scoped diff

**Files:**
- Review: `crates/trading-research/src/shock_candidate_oos.rs`
- Review: `docs/plans/2026-09-20-shock-oos-progress-bar-design.md`
- Review: `docs/plans/2026-09-20-shock-oos-progress-bar.md`

**Step 1: Inspect only the scoped diff**

```bash
git diff -- crates/trading-research/src/shock_candidate_oos.rs docs/plans/2026-09-20-shock-oos-progress-bar.md
```

Expected: no model, ledger, persistence, quality-gate, or launcher behavior changes.

**Step 2: Report the operator restart command**

State that an already running OOS process must be stopped and restarted to load the rebuilt release binary.
