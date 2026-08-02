# Crowd Entry Terminal Data Blocks Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace Crowd Entry's terse and repetitive state rows with material-event Chinese data blocks containing the actual zone, flow, OI, depth, evidence, and fixed ten-minute timing data.

**Architecture:** Keep all localization and rendering pure in `src/crowd_entry/display.rs`, using existing `ForecastDraft`, `ZoneFeaturesV1`, and `IntentAssessment` values. Keep emission policy in `src/crowd_entry/runtime.rs` with terminal-only per-zone state that allows one registration, one pre-registration conflict, and at most one post-registration reversal display without changing `ForecastBook` or persistence.

**Tech Stack:** Rust, chrono, existing Crowd Entry schemas, Tokio process integration tests, Cargo test.

---

### Task 1: Render auditable registration, reversal, and conflict blocks

**Files:**
- Modify: `src/crowd_entry/display.rs`

**Step 1: Write failing formatter tests**

Add fixtures for `ForecastDraft`, `ZoneFeaturesV1`, and `IntentAssessment`. Assert that a long registration block contains:

```rust
assert!(block.contains("疑似散户多单开仓区"));
assert!(block.contains("证据分，非概率"));
assert!(block.contains("买方加速 2.00x"));
assert!(block.contains("60秒CVD +30.00 BTC"));
assert!(block.contains("OI +0.200%"));
assert!(block.contains("卖盘变化 -12.0%"));
assert!(block.contains("区间高点"));
assert!(block.contains("买方加速"));
assert!(block.contains("固定十分钟"));
assert!(block.contains("后续只记录路径"));
```

Add separate tests proving:

- short direction is labeled `疑似散户空单开仓区`;
- stale and absent OI are printed explicitly rather than as zero;
- reversal distinguishes frozen and current direction;
- conflict is one block containing both reason lists and `方向不明 · 不登记`.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test --lib crowd_entry::display::tests:: -- --nocapture
```

Expected: compilation fails because the data-block formatter API does not exist.

**Step 3: Implement the formatter input and localized mappings**

Add a borrowing view:

```rust
pub struct CrowdEntryDisplayData<'a> {
    pub draft: &'a ForecastDraft,
    pub features: &'a ZoneFeaturesV1,
    pub assessment: &'a IntentAssessment,
    pub observed_at_ms: i64,
}
```

Add pure formatters:

```rust
pub fn format_registered_block(data: CrowdEntryDisplayData<'_>) -> String;
pub fn format_reversal_block(
    data: CrowdEntryDisplayData<'_>,
    frozen: ForecastDirection,
) -> String;
pub fn format_conflict_block(data: CrowdEntryDisplayData<'_>) -> String;
```

Implement localized mappings for `ZoneSource`, `IntentReason`, and `DepthPressure`. Format missing numeric options as `不可用`, stale OI as `已过期`, signed CVD/price/OI values with a leading sign, target time in local terminal time, and remaining time as nonnegative seconds.

Delete the old terse registration/conflict/reversal row formatters after callers migrate.

**Step 4: Run tests to verify GREEN**

Run:

```bash
cargo test --lib crowd_entry::display::tests:: -- --nocapture
```

Expected: all display formatter tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/display.rs
git commit -m "feat: render crowd entry research data blocks"
```

### Task 2: Emit only material per-zone terminal events

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write failing runtime state tests**

Replace the transition-enum test with terminal-emission policy tests:

```rust
assert!(mark_conflict_once(&mut states, &zone_id));
assert!(!mark_conflict_once(&mut states, &zone_id));

mark_registered(&mut states, &zone_id, ForecastDirection::Long);
assert!(!mark_reversal_once(
    &mut states,
    &zone_id,
    ForecastDirection::Long,
));
assert!(mark_reversal_once(
    &mut states,
    &zone_id,
    ForecastDirection::Short,
));
assert!(!mark_reversal_once(
    &mut states,
    &zone_id,
    ForecastDirection::Long,
));
assert!(!mark_reversal_once(
    &mut states,
    &zone_id,
    ForecastDirection::Short,
));
```

This proves score oscillation cannot generate another terminal reversal block.

**Step 2: Run the focused test to verify RED**

Run:

```bash
cargo test --lib crowd_entry::runtime::tests:: -- --nocapture
```

Expected: failure because the material-event state helpers do not exist.

**Step 3: Implement terminal-only emission state**

Use a state record independent from `ForecastBook`:

```rust
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ZoneDisplayState {
    conflict_reported: bool,
    frozen: Option<ForecastDirection>,
    reversal_reported: bool,
}
```

Rules:

- `Watching` produces no output and does not clear reported flags;
- `Conflict` calls `format_conflict_block` only if `mark_conflict_once` returns true;
- `Registered` freezes display direction and prints `format_registered_block` once;
- `PathUpdated` always remains in `ForecastBook`, but prints `format_reversal_block` only on the first direction different from frozen;
- returning to frozen direction and subsequent oscillation print nothing.

Pass the existing draft, assessment, features, and observation time to display formatters. Do not modify scoring, registration, recorder, or settlement calls.

**Step 4: Run focused tests to verify GREEN**

Run:

```bash
cargo test --lib crowd_entry::runtime::tests:: -- --nocapture
cargo test --lib crowd_entry:: -- --nocapture
```

Expected: runtime policy and all Crowd Entry unit tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs
git commit -m "fix: show only material crowd entry events"
```

### Task 3: Verify real process output contract

**Files:**
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Strengthen the failing process assertions**

Assert the captured foreground output includes:

```rust
assert!(output.contains("疑似散户多单开仓区"));
assert!(output.contains("订单流"));
assert!(output.contains("CVD/价格"));
assert!(output.contains("区域来源"));
assert!(output.contains("证据分，非概率"));
assert!(output.contains("固定十分钟"));
```

Assert it excludes:

```rust
assert!(!output.contains("[翻转] 区域"));
assert!(!output.contains("direction="));
assert!(!output.contains("state="));
```

Keep the existing assertions proving one registration, first Ctrl-C exit, isolated output files, and no signal to other services.

**Step 2: Run process test to verify RED**

Run:

```bash
cargo test --test crowd_entry_forecast_process -- --nocapture
```

Expected: failure because the current process still prints terse rows.

**Step 3: Complete only the minimum wiring needed by the test**

Adjust fixture values only if necessary to expose OI and depth fields. Do not weaken health or registration gates.

**Step 4: Run process test to verify GREEN**

Run:

```bash
cargo test --test crowd_entry_forecast_process -- --nocapture
```

Expected: one detailed registration block, no legacy terse rows, and clean first-SIGINT exit.

**Step 5: Commit**

```bash
git add tests/crowd_entry_forecast_process.rs
git commit -m "test: enforce crowd entry data block output"
```

### Task 4: Full verification and delivery

**Files:**
- Verify only

**Step 1: Check formatting and patches**

Run:

```bash
cargo fmt --check
git diff --check
git status --short
```

Expected: all checks succeed and only intended commits remain.

**Step 2: Run the full test suite**

Run:

```bash
cargo test -- --format terse
```

Expected: zero failures; only the repository's existing explicitly ignored research tests remain ignored.

**Step 3: Build the actual release binary**

Run:

```bash
cargo build --release
```

Expected: optimized binary builds in the isolated Crowd Entry worktree.

**Step 4: Integrate onto latest main and verify again**

Fetch `origin/main`, cherry-pick the new commits into the clean integration worktree, verify the remote main is an ancestor, and run the full suite from the integration worktree.

**Step 5: Push main without force**

```bash
git push origin HEAD:main
git ls-remote origin refs/heads/main
```

Expected: remote main points to the verified integration commit.

