# Depth Behavior CSV Schema Rotation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent the depth-behavior recorder from appending 21-column rows beneath an incompatible legacy header.

**Architecture:** Route the depth-behavior batch writer through the existing managed CSV writer and `RotateTimestampedLegacyExtensionOnMismatch` policy. Keep the configured v3 path stable, archive incompatible files atomically under the existing path lock, and preserve batch append behavior.

**Tech Stack:** Rust, existing `app::csv_writer`, Cargo unit tests.

---

### Task 1: Reproduce Legacy Header Mixing

**Files:**
- Modify: `src/liquidity/microstructure.rs`
- Test: `src/liquidity/microstructure.rs`

**Step 1: Write the failing test**

Add a unit test beside `managed_path_lock_blocks_depth_behavior_append` that:

1. creates a unique temporary CSV containing `legacy_a,legacy_b\nold,record\n`;
2. appends one complete `DepthBehaviorWindowRow` through `append_depth_behavior_window_csv`;
3. expects the configured path to begin with the exact current 21-column header;
4. expects every current-file row to contain 21 fields;
5. expects one timestamped `.legacy.<timestamp>.csv` sibling containing the original fixture;
6. appends a second row and verifies no second legacy file is created.

Use real filesystem behavior and remove the current and legacy fixtures at the end.

**Step 2: Run the focused test to verify it fails**

Run:

```bash
cargo test managed_path_lock_tests::depth_behavior_append_rotates_legacy_header -- --exact
```

Expected: FAIL because the configured path still starts with `legacy_a,legacy_b` and contains a mixed-width row.

**Step 3: Commit the failing regression test**

```bash
git add src/liquidity/microstructure.rs
git commit -m "test: reproduce depth behavior csv schema mixing"
```

### Task 2: Route the Recorder Through Managed CSV Rotation

**Files:**
- Modify: `src/app/csv_writer.rs`
- Modify: `src/liquidity/microstructure.rs`
- Test: `src/liquidity/microstructure.rs`

**Step 1: Expose the existing batch helper within the crate**

Change `append_csv_rows` visibility from `pub(super)` to `pub(crate)` so the liquidity module can reuse the same locked header policy without duplicating migration logic.

**Step 2: Define the current header once**

Add a `DEPTH_BEHAVIOR_WINDOW_CSV_HEADER` constant containing the existing 21 field names in their persisted order.

**Step 3: Replace manual append logic**

Convert each `DepthBehaviorWindowRow` to a `Vec<String>` preserving current numeric formatting and call:

```rust
append_csv_rows(
    path,
    DEPTH_BEHAVIOR_WINDOW_CSV_HEADER,
    &fields,
    CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch,
)
```

Remove the local open/header/write implementation. Do not change calculations or column order.

**Step 4: Run the focused test to verify it passes**

Run:

```bash
cargo test managed_path_lock_tests::depth_behavior_append_rotates_legacy_header -- --exact
```

Expected: PASS.

**Step 5: Run related tests**

Run:

```bash
cargo test managed_path_lock_tests -- --nocapture
cargo test app::csv_writer::tests -- --nocapture
```

Expected: PASS with no failed tests.

**Step 6: Commit the fix**

```bash
git add src/app/csv_writer.rs src/liquidity/microstructure.rs
git commit -m "fix: rotate incompatible depth behavior csv"
```

### Task 3: Full Verification and Runtime Migration

**Files:**
- Runtime artifact: `logs/depth_behavior_windows_v3.csv`
- Runtime output: `logs/crowd_entry_v6_2_clean/`

**Step 1: Run repository verification**

Run:

```bash
cargo fmt --check
cargo test
cargo build --release
git diff --check
```

Expected: all commands exit 0.

**Step 2: Restart the research-only services from the project root**

Stop the supervised research session and Crowd Entry clean sampler, then restart both from `/Users/dongqing/trading_system` using the release binary and absolute configuration/output paths. Do not enable Live trading.

**Step 3: Verify automatic rotation**

Confirm:

- `logs/depth_behavior_windows_v3.csv` starts with the 21-column header;
- at least one timestamped legacy sibling preserves the old mixed-schema file;
- every new current row has 21 fields;
- new Crowd Entry `frame.v3` rows contain non-default lifecycle features;
- both processes are running from `/Users/dongqing/trading_system`.

**Step 4: Merge locally to main**

After all checks pass, merge `codex/depth-behavior-csv-rotation` into `main` without pushing.

