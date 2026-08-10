# Crowd Entry v6 Data Alignment and Spoof Lifecycle Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Repair v6 opportunity identity and replace saturated one-update spoof flags with causal, continuous order-lifecycle features without weakening any OOS release gate.

**Architecture:** A v6 training observation is identified by its exact signal timestamp; its canonical ten-minute target is always `signal_ts_ms + 600_000`. Legacy markout timestamps may be accepted only for the same observation and within one second of that canonical target, after which the stored target is canonicalized. Depth behavior is accumulated per `(side, price)` across a bounded five-second window so add-then-cancel and cancel-then-refill behavior becomes quantity-weighted continuous evidence; those facts are propagated through a versioned joint frame and selected for training only when they vary.

**Tech Stack:** Rust, Cargo integration tests, CSV/Serde data contracts, deterministic walk-forward logistic training.

---

### Task 1: Canonicalize ten-minute target identity

**Files:**
- Modify: `tests/crowd_entry_joint_path_dataset.rs`
- Modify: `src/research/crowd_entry_joint_path/dataset.rs`

**Step 1: Write the failing tests**

Add a dataset fixture whose signal is `2026-08-10T00:00:05.341Z` while its legacy markout target is `2026-08-10T00:10:05Z`. Assert that the sample is retained and its stored target is exactly `signal_ts_ms + 600_000`. Add a second fixture whose target differs from the canonical target by more than one second; assert that it is rejected and `misaligned_target_rows` is incremented.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test crowd_entry_joint_path_dataset canonical_target -- --nocapture`

Expected: FAIL because the dataset currently retains the rounded legacy target and has no misalignment counter.

**Step 3: Write the minimal implementation**

In `build_joint_frame_dataset`, calculate:

```rust
let canonical_target_ts_ms = state.sample_ts_ms + 600_000;
if (markout.target_ts_ms - canonical_target_ts_ms).abs() > 1_000 {
    summary.misaligned_target_rows += 1;
    previous = Some(state);
    continue;
}
```

Pass the canonical timestamp into target construction instead of retaining the source string's rounded timestamp. Never match a different signal by nearest time.

**Step 4: Run focused tests**

Run: `cargo test --test crowd_entry_joint_path_dataset -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add tests/crowd_entry_joint_path_dataset.rs src/research/crowd_entry_joint_path/dataset.rs
git commit -m "fix: canonicalize v6 target identity"
```

### Task 2: Preserve millisecond timestamps in newly recorded markouts

**Files:**
- Modify: `src/app/microstructure_samples.rs`
- Test: `src/app/microstructure_samples.rs`

**Step 1: Write the failing test**

Add a unit test asserting `format_time_ms(341)` returns an RFC3339-like UTC string containing `.341Z` and that exact-second values remain parseable.

**Step 2: Run test to verify it fails**

Run: `cargo test microstructure_samples::checkpoint_tests::format_time_preserves_milliseconds -- --exact --nocapture`

Expected: FAIL because the formatter currently truncates milliseconds.

**Step 3: Write the minimal implementation**

Format with `%Y%m%dT%H%M%S%.3fZ`, preserving exactly three fractional digits. This repairs future recordings while Task 1 safely normalizes already-recorded whole-second targets.

**Step 4: Run focused tests**

Run: `cargo test microstructure_samples::checkpoint_tests -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/microstructure_samples.rs
git commit -m "fix: preserve markout timestamp milliseconds"
```

### Task 3: Accumulate causal per-level depth lifecycles

**Files:**
- Modify: `tests/microstructure_upgrade.rs`
- Modify: `src/liquidity/microstructure.rs`

**Step 1: Write the failing lifecycle tests**

Cover these cases with `DepthBehaviorWindowAccumulator`: (a) a bid level added and later cancelled in the same five-second window produces positive bid add-then-cancel quantity/share; (b) a cancellation without a prior add produces zero add-then-cancel quantity; (c) ask and bid lifecycles remain separate; (d) a tiny cancelled level contributes only its quantity weight and does not saturate the window.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test microstructure_upgrade depth_lifecycle -- --nocapture`

Expected: FAIL because current `churn_score = min(add, cancel)` is calculated inside one mutually exclusive delta and is structurally zero.

**Step 3: Write the minimal lifecycle tracker**

Add an internal map keyed by a stable side-and-price key. Track outstanding added quantity per level. On a later cancellation, consume prior added quantity and record `add_then_cancel_qty`; on a later add following a cancellation, record `cancel_then_refill_qty`. Aggregate bid and ask separately and divide by side-relevant gross changed quantity with a finite zero fallback.

The public window/snapshot facts must include:

```rust
pub bid_add_then_cancel_qty: f64,
pub ask_add_then_cancel_qty: f64,
pub bid_cancel_then_refill_qty: f64,
pub ask_cancel_then_refill_qty: f64,
pub bid_add_then_cancel_share: f64,
pub ask_add_then_cancel_share: f64,
pub bid_cancel_then_refill_share: f64,
pub ask_cancel_then_refill_share: f64,
```

Keep `suspected_spoof_liquidity` as display-only compatibility output derived from continuous facts; do not use it as a training feature.

**Step 4: Run focused tests**

Run: `cargo test --test microstructure_upgrade -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add tests/microstructure_upgrade.rs src/liquidity/microstructure.rs
git commit -m "feat: track causal depth order lifecycles"
```

### Task 4: Propagate versioned lifecycle facts into v6 frames

**Files:**
- Modify: `src/crowd_entry/joint_path.rs`
- Modify: `src/crowd_entry/joint_path/input.rs`
- Modify: `src/crowd_entry/joint_path/recorder.rs`
- Modify: `src/app/microstructure_samples/rows.rs`
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/research/crowd_entry_joint_path/dataset.rs`
- Modify: `tests/crowd_entry_joint_path_contract.rs`
- Modify: `tests/crowd_entry_joint_path_dataset.rs`

**Step 1: Write failing contract and round-trip tests**

Assert the four continuous lifecycle shares survive liquidity snapshot -> microstructure CSV -> joint frame -> historical dataset. Assert the joint frame schema/protocol is newer than the old `crowd_entry_joint_frame.v2` / `crowd_entry_joint_path_mc.v6.1` semantics.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test crowd_entry_joint_path_contract --test crowd_entry_joint_path_dataset -- --nocapture`

Expected: FAIL because the fields and version bump do not exist.

**Step 3: Implement propagation and safe schema rotation**

Add optional/defaulted CSV fields so old snapshots remain readable, propagate them into `JointDepthBehaviorStateV1`, bump frame schema to `crowd_entry_joint_frame.v3`, and bump the internal Monte Carlo protocol to `crowd_entry_joint_path_mc.v6.2`. Ensure a file with the old header is rotated or rejected before appending a new-width row; never silently append incompatible columns.

**Step 4: Run contract tests**

Run: `cargo test --test crowd_entry_joint_path_contract --test crowd_entry_joint_path_dataset -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/joint_path.rs src/crowd_entry/joint_path/input.rs src/crowd_entry/joint_path/recorder.rs src/app/microstructure_samples.rs src/app/microstructure_samples/rows.rs src/research/crowd_entry_joint_path/dataset.rs tests/crowd_entry_joint_path_contract.rs tests/crowd_entry_joint_path_dataset.rs
git commit -m "feat: propagate v6 depth lifecycle features"
```

### Task 5: Train on continuous depth evidence and block constant selected features

**Files:**
- Modify: `src/main/dispatch.rs`
- Modify: `src/research/crowd_entry_joint_path/dataset.rs`
- Modify: `src/research/crowd_entry_joint_path/training.rs`
- Modify: `tests/crowd_entry_joint_path_training.rs`
- Modify: `tests/crowd_entry_joint_path_cli.rs`

**Step 1: Write failing feature-selection tests**

Assert the selected v6 feature list includes continuous bid/ask lifecycle shares and excludes `suspected_spoof_liquidity`, `rapid_execution`, `max_churn_score`, and `max_vacuum_score`. Add a training fixture where one selected lifecycle feature is constant and assert candidate construction is rejected with a named zero-variance blocker rather than being normalized through `1e-9`.

**Step 2: Run tests to verify they fail**

Run: `cargo test --test crowd_entry_joint_path_training --test crowd_entry_joint_path_cli -- --nocapture`

Expected: FAIL because the CLI selects only the original eleven features and normalization currently hides constant selected features.

**Step 3: Implement continuous feature selection and variance validation**

Select the four lifecycle shares plus the existing continuous pulling/refill/cancel/execute ratios. Validate each selected feature is finite and has standard deviation greater than the configured numerical floor in the training partition; report the exact feature name on failure. Do not relax fold size, purge horizon, session coverage, volatility coverage, Brier, Log Loss, or v5 comparison gates.

**Step 4: Run focused tests**

Run: `cargo test --test crowd_entry_joint_path_training --test crowd_entry_joint_path_cli -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/dispatch.rs src/research/crowd_entry_joint_path/dataset.rs src/research/crowd_entry_joint_path/training.rs tests/crowd_entry_joint_path_training.rs tests/crowd_entry_joint_path_cli.rs
git commit -m "fix: use discriminative v6 depth features"
```

### Task 6: Re-audit fixed snapshots and run regression verification

**Files:**
- Modify: `artifacts/research_runs/crowd_entry_v6_1_reprocess_20260810_1115/audit_v6_data.py` only if the schema-aware audit requires it
- Create: `artifacts/research_runs/crowd_entry_v6_1_reprocess_20260810_1115/v6_2_repair_verification.json`

**Step 1: Run formatting and focused regression**

Run: `cargo fmt --check`

Run: `cargo test --test microstructure_upgrade --test crowd_entry_joint_path_contract --test crowd_entry_joint_path_dataset --test crowd_entry_joint_path_training --test crowd_entry_joint_path_cli -- --nocapture`

Expected: PASS.

**Step 2: Run broader joint-path regression**

Run: `cargo test crowd_entry_joint_path -- --nocapture`

Expected: PASS.

**Step 3: Rebuild the immutable audit dataset**

Run the repository's v6 dataset/training command against the fixed audit snapshot. Record counts, target-normalization totals, feature variance, fold train/validation counts, sessions, volatility buckets, and exact v5 pairs in `v6_2_repair_verification.json`.

Expected: time identity mismatches within tolerance are canonicalized; nearest-signal matches remain zero; old spoof booleans are not selected; no candidate is promoted unless every existing OOS gate passes. With the current 36.57-minute snapshot, training is still expected to stop at insufficient purged history rather than fabricate a model.

**Step 4: Inspect the working tree**

Run: `git status --short`

Expected: only intentional source/test/audit changes plus the pre-existing untracked `artifacts/crowd_entry/candidates/` and `artifacts/crowd_entry/joint_path_v6.json`, which must remain unstaged.

**Step 5: Commit verification artifacts if changed**

```bash
git add artifacts/research_runs/crowd_entry_v6_1_reprocess_20260810_1115/audit_v6_data.py artifacts/research_runs/crowd_entry_v6_1_reprocess_20260810_1115/v6_2_repair_verification.json
git commit -m "test: verify v6 data identity repair"
```
