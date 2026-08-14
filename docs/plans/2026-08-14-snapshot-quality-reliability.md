# Snapshot Quality Reliability Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve the strict two-second causal snapshot gate while preventing display-triggered warm-up gaps, covering M2/M3 boundaries, stopping invalid OOS restart storms, and retaining precise rejection provenance.

**Architecture:** Operational ownership stays in shell launchers, causal boundary recording stays in the microstructure recorder, and candidate lifecycle semantics stay in `ten_minute_m2/live_shadow.rs`. Boundary coverage adds only a small 500 ms capture burst in the final two seconds before M2/M3 observation boundaries; probability models and execution-grade calculations are unchanged.

**Tech Stack:** Bash 3.2, Rust, Cargo integration tests, Python `unittest`/subprocess launcher tests.

---

### Task 1: Preserve candidate rejection provenance

**Files:**
- Modify: `tests/ten_minute_m2_live_shadow.rs`
- Modify: `src/research/ten_minute_m2/live_shadow.rs:550-558`

1. Add a settlement test that first rejects M2 candidates with `snapshot_not_high_quality`, then settles the event and asserts the original reason remains in state and the terminal CSV representation.
2. Run `cargo test --test ten_minute_m2_live_shadow settlement_preserves_original_missing_prediction_reason -- --exact`; expect failure because settlement currently replaces the reason with `missing_prediction`.
3. Change the missing-prediction settlement branch to call `reject_candidate` only when `candidate.reason` is empty; otherwise retain the existing terminal reason.
4. Re-run the focused test and the complete `ten_minute_m2_live_shadow` integration test; expect pass.
5. Commit the test and implementation.

### Task 2: Stop the invalid future-OOS restart loop

**Files:**
- Create: `scripts/tests/test_ten_minute_m2_future_oos_launcher.sh`
- Modify: `scripts/start_ten_minute_m2_future_oos.sh:4-90`
- Modify: `scripts/start_all_strategy_research.sh:57-61,194-201`

1. Add a shell fixture with an initialized output directory containing frozen models but no legacy artifact model directory; assert launcher `--once` reaches a fake binary rather than failing preflight.
2. Run the fixture; expect failure with `M2 frozen model is missing` from the obsolete artifact path.
3. Make the launcher default model source `${OUTPUT_DIR}/models` for an initialized OOS directory, retaining `--models-dir` for first initialization.
4. Add a supervisor preflight/helper test showing a permanently invalid OOS child is disabled after one clear diagnostic instead of restarted every five seconds.
5. Implement a permanent-failure status from the launcher and teach `start_all_strategy_research.sh` not to restart that child; keep the main research service running.
6. Run both shell tests and `bash -n` on changed launchers; expect pass.
7. Commit the launcher fix.

### Task 3: Make the pricing display attach by default

**Files:**
- Create: `scripts/tests/test_ten_minute_pricing_display_attach.sh`
- Modify: `scripts/start_ten_minute_pricing_display.sh:10-150`

1. Add a shell fixture that supplies a healthy fake liquidity endpoint/process and a fake all-strategy launcher; assert the display does not invoke the launcher and does not terminate the existing backend on cleanup.
2. Run the fixture; expect failure because the display unconditionally starts `start_all_strategy_research.sh`.
3. Add default attach detection using the existing liquidity health endpoint, plus explicit `--restart-backend`. Track backend ownership and stop it only when this display started it.
4. Add the complementary fixture case: no healthy backend causes one backend start and cleanup stops that owned process.
5. Run the shell test and `bash -n scripts/start_ten_minute_pricing_display.sh`; expect pass.
6. Commit the display ownership fix.

### Task 4: Cover M2/M3 causal boundaries

**Files:**
- Modify: `src/app/tests/microstructure_samples.rs`
- Modify: `src/app/microstructure_samples.rs:39-70,320-410,485-490`
- Modify: `tests/ten_minute_m2_live_shadow.rs`
- Modify: `src/research/ten_minute_m2/live_shadow.rs:602-646`

1. Add recorder tests feeding 500 ms snapshots around minute offsets `:02` and `:03`; assert `model_boundary` rows appear only in the final two seconds before each boundary and are rate-limited to 500 ms.
2. Run the focused app tests; expect failure because no boundary rows exist.
3. Add a boundary-window helper and a separate last-boundary-capture timestamp. Emit `model_boundary` rows at most every 500 ms without changing the five-second periodic cadence or quality fields.
4. Re-run the focused recorder tests; expect pass.
5. Add a live-shadow test where the newest causal row is degraded but an earlier execution-grade row is inside two seconds; assert the qualifying causal row is used. Also assert no post-boundary row is ever used.
6. Run the live-shadow test; expect failure because selection currently validates only the newest raw row.
7. Select the latest qualifying causal snapshot inside the two-second window; when none qualifies, preserve the existing missing/stale/quality rejection classification based on the latest causal row.
8. Re-run focused and complete M2 live-shadow tests; expect pass.
9. Commit boundary coverage and selection.

### Task 5: Full verification and operational smoke

**Files:**
- Modify: `docs/plans/2026-08-14-snapshot-quality-reliability.md` with verification evidence if useful.

1. Run all new shell fixtures and Python dashboard tests.
2. Run `cargo fmt --check` and focused Rust suites.
3. Run complete `cargo test`; expect exit 0.
4. Run a read-only/isolated display smoke proving an existing healthy backend is attached without changing its PID or run id.
5. Inspect git diff/status and confirm strategy coefficients, probability logic, and the two-second gate are unchanged.
6. Commit verification notes if added.
