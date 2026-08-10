# Crowd Entry Ex-Ante Path Forecast Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make Crowd Entry produce one causal T0 forecast by simulating the complete ten-minute joint market path, including cancellation/refill/execution states, and derive its formal UP/DOWN direction from mutually exclusive terminal path outcomes.

**Architecture:** Keep the fixed T0 and settlement lifecycle. Repair the ordered path tracker first, then extend the existing v6 moving-block state with depth-behavior facts already emitted by the liquidity engine. The v6 simulator will stitch historically contiguous five-second joint transitions, audit each simulated price path against the structural zones, aggregate terminal direction/mechanism counts, and expose one unconditional direction probability without the legacy 57% advice shortcut.

**Tech Stack:** Rust 2024, serde/serde_json, existing deterministic RNG, existing liquidity depth-behavior snapshots, append-only CSV recorders, and Cargo tests.

---

### Task 1: Repair ordered sweep/reclaim tracking

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs:111-210`
- Test: `src/crowd_entry/path_monte_carlo.rs:860-1420`

**Step 1: Write the failing first-touch regression test**

Create a short-direction tracker whose initial price is in the entry zone. Activate short flow, advance once into the adverse zone, finish above the opening price, and assert:

```rust
assert!(trace.adverse_liquidity_touched);
assert!(!trace.reclaimed_entry_zone);
assert_eq!(outcome.path_mechanism, PathMechanism::LiquiditySweepNoReclaim);
```

**Step 2: Run the focused test and verify RED**

Run: `cargo test first_adverse_touch_does_not_reclaim_on_the_same_step -- --exact`

Expected: FAIL because `reclaimed_entry_zone` is currently set during the same segment.

**Step 3: Implement the minimum ordered-state fix**

Capture `adverse_was_touched` before updating the adverse state. Set reclaim only on a later step and only when the current endpoint is directionally back through the entry boundary. Reuse the endpoint semantics already proven in `path_display_state.rs`; do not use segment overlap as proof of reclaim.

**Step 4: Add and run the later-return GREEN test**

Add the next step back through the entry boundary and assert `LiquiditySweepReclaim` for both long and short contexts.

Run: `cargo test crowd_entry::path_monte_carlo`

Expected: all path tests pass, including the new RED/GREEN regression.

**Step 5: Commit**

```bash
git add src/crowd_entry/path_monte_carlo.rs
git commit -m "fix: require ordered crowd path reclaim"
```

### Task 2: Add causal depth-behavior state to the joint frame

**Files:**
- Modify: `src/crowd_entry/joint_path.rs`
- Modify: `src/crowd_entry/joint_path_input.rs`
- Modify: `src/crowd_entry/joint_path_frame_recorder.rs`
- Modify: `src/research/crowd_entry_joint_path/dataset.rs`
- Modify: `src/research/crowd_entry_joint_path/training.rs`
- Test: `tests/crowd_entry_joint_path_contract.rs`
- Test: `tests/crowd_entry_joint_path_input.rs`
- Test: `tests/crowd_entry_joint_path_dataset.rs`

**Step 1: Write failing live/historical parity tests**

Extend the shared ordered feature list with normalized T0 facts:

```text
bid_pulling_share
ask_pulling_share
bid_refill_share
ask_refill_share
cancel_to_execute_log_ratio
add_to_cancel_log_ratio
execution_share
max_churn_score
max_vacuum_score
rapid_execution
suspected_spoof_liquidity
```

Test that live and historical adapters emit the exact same feature order and that missing/stale depth behavior returns `NotReady`, never numeric zero.

**Step 2: Run the focused tests and verify RED**

Run:

```bash
cargo test --test crowd_entry_joint_path_contract
cargo test --test crowd_entry_joint_path_input
cargo test --test crowd_entry_joint_path_dataset
```

Expected: FAIL because `JointMarketFrameV1` and the feature lists do not yet contain depth behavior.

**Step 3: Extend the frame and validation contract**

Add finite normalized depth-behavior fields to `JointMarketFrameV1`. Derive them only from a fresh `DepthBehaviorSnapshotV1` whose `observed_at_ms <= frame.end_ts_ms`. Reject future, stale, invalid, or empty windows. Bump the frame schema and joint-path protocol identity so the old artifact cannot be silently reused.

**Step 4: Preserve append-only recorder compatibility**

Update the joint-frame CSV header and row writer. Rotate an incompatible old header using the repository's existing recorder rotation pattern; never append the new shape under the v1 header.

**Step 5: Extend the historical adapter causally**

Parse recorded behavior fields or join the depth-behavior window whose end timestamp is the latest timestamp not after the frame cutoff. Reject nearest-future joins. Record missing/stale behavior counts in the dataset summary.

**Step 6: Run focused tests and verify GREEN**

Run the three commands from Step 2.

Expected: all contract, live-input, and dataset tests pass.

**Step 7: Commit**

```bash
git add src/crowd_entry/joint_path.rs src/crowd_entry/joint_path_input.rs src/crowd_entry/joint_path_frame_recorder.rs src/research/crowd_entry_joint_path/dataset.rs src/research/crowd_entry_joint_path/training.rs tests/crowd_entry_joint_path_contract.rs tests/crowd_entry_joint_path_input.rs tests/crowd_entry_joint_path_dataset.rs
git commit -m "feat: condition joint paths on depth behavior"
```

### Task 3: Audit every v6 simulation as a complete ordered path

**Files:**
- Modify: `src/crowd_entry/joint_path.rs`
- Modify: `src/crowd_entry/joint_path_monte_carlo.rs`
- Test: `tests/crowd_entry_joint_path_monte_carlo.rs`

**Step 1: Write failing terminal-partition tests**

Define a simulation context containing T0 price, primary crowd direction, entry zone, and adverse zone. Add synthetic contiguous blocks that deterministically produce:

- direct UP;
- direct DOWN;
- adverse sweep followed by later reclaim and UP;
- adverse sweep without reclaim and DOWN.

Assert the joint terminal/mechanism counts are mutually exclusive, sum to `valid_paths`, and reconcile with `up_paths`, `down_paths`, and `tie_paths`.

**Step 2: Run the simulator test and verify RED**

Run: `cargo test --test crowd_entry_joint_path_monte_carlo`

Expected: FAIL because v6 currently retains only accumulated return and has no ordered zone/mechanism audit.

**Step 3: Implement path-level price and mechanism tracking**

Start every path at the T0 mid price. Apply each stitched five-second log return to a simulated price and pass consecutive prices into the repaired ordered tracker. Keep sampled next-state features joint with their returns, including the new depth-behavior fields. Do not add manual spoof or reversal bonuses.

**Step 4: Add the joint outcome table**

Extend `JointPathEstimateV1` with terminal/mechanism counts and unconditional probabilities. Validate that the complete joint partition equals valid path mass. Compute:

```text
P(UP)   = sum P(UP, mechanism)
P(DOWN) = sum P(DOWN, mechanism)
```

Conditional mechanism percentages may be derived only after the unconditional table is complete.

**Step 5: Prove T0 causality and seed reproducibility**

Add tests that poison all post-T0 external inputs and confirm the seeded estimate is unchanged. Re-run the same artifact/state/seed twice and compare the full joint table, not only `raw_p_up`.

**Step 6: Run focused tests and verify GREEN**

Run: `cargo test --test crowd_entry_joint_path_monte_carlo`

Expected: all simulator tests pass.

**Step 7: Commit**

```bash
git add src/crowd_entry/joint_path.rs src/crowd_entry/joint_path_monte_carlo.rs tests/crowd_entry_joint_path_monte_carlo.rs
git commit -m "feat: aggregate complete crowd path outcomes"
```

### Task 4: Replace threshold advice with formal terminal direction

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs:732-790`
- Modify: `src/crowd_entry/path_monte_carlo_recorder.rs`
- Modify: `src/crowd_entry/display.rs:470-570`
- Modify: `src/crowd_entry/settlement.rs`
- Test: `src/crowd_entry/path_monte_carlo.rs`
- Test: `tests/crowd_entry_joint_path_observability.rs`

**Step 1: Write failing decision-semantics tests**

Use the reported case shape: follow 57.9%, opposite 42.1%, and opposite sweep-reclaim 28.3% unconditional / 67.1% conditional. Assert that:

- the formal direction is derived from 57.9% versus 42.1%;
- 67.1% is never compared with either terminal marginal;
- the explanation exposes both 28.3% and 67.1%;
- no separate `57% => Follow` shortcut can change the formal direction.

Add the complementary case where the complete unconditional opposite marginal exceeds follow even though no single opposite mechanism exceeds 57%; the formal direction must be opposite.

**Step 2: Run focused tests and verify RED**

Run:

```bash
cargo test crowd_entry::path_monte_carlo
cargo test --test crowd_entry_joint_path_observability
```

Expected: FAIL under the current early-return advice rule and conditional-only display.

**Step 3: Introduce one terminal decision value**

Derive the formal relation from unconditional terminal marginals after activation. Keep mechanism selection as an explanation attached to that relation. Remove the advice threshold from this relation decision; retain research/calibration readiness gates separately.

**Step 4: Correct the card wording**

Replace `人工建议` with `模型方向` and `方向依据`. Display mechanism rows as:

```text
反向扫后收回   总体28.3% · 占反向路径67.1%
```

Keep the fixed settlement target, seed, path count, calibration state, and research-only warning.

**Step 5: Keep settlement scoring aligned**

Score the same unconditional UP/DOWN terminal probability that produced the formal direction. Do not score an advice label or conditional mechanism percentage.

**Step 6: Run focused tests and verify GREEN**

Run the two commands from Step 2.

Expected: all decision and display tests pass.

**Step 7: Commit**

```bash
git add src/crowd_entry/path_monte_carlo.rs src/crowd_entry/path_monte_carlo_recorder.rs src/crowd_entry/display.rs src/crowd_entry/settlement.rs tests/crowd_entry_joint_path_observability.rs
git commit -m "fix: derive crowd direction from terminal paths"
```

### Task 5: Wire the ex-ante v6 estimate without post-T0 revisions

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/dual_shadow.rs`
- Modify: `src/crowd_entry/dual_shadow_recorder.rs`
- Modify: `src/crowd_entry/joint_path_recorder.rs`
- Test: `tests/crowd_entry_joint_path_lifecycle.rs`
- Test: `tests/crowd_entry_dual_shadow_state.rs`
- Test: `tests/crowd_entry_dual_shadow_settlement.rs`

**Step 1: Write failing fixed-T0 lifecycle tests**

Prove that one formal v6 forecast:

- consumes no feature timestamp after its observation time;
- simulates exactly 120 five-second steps to T0+600 seconds;
- freezes its terminal probability and joint explanation once;
- ignores later live frames for that contract's forecast;
- still accepts later prices only through the settlement/path-audit pipeline.

**Step 2: Run lifecycle tests and verify RED where wiring is incomplete**

Run:

```bash
cargo test --test crowd_entry_joint_path_lifecycle
cargo test --test crowd_entry_dual_shadow_state
cargo test --test crowd_entry_dual_shadow_settlement
```

**Step 3: Pass structural context into the one-time v6 evaluation**

At T0, resolve the crowd primary direction and non-overlapping structural zones, then call the complete-path simulator once with the fixed 600-second horizon. Persist the full estimate, formal direction, artifact identity, and seed.

**Step 4: Keep later data out of the forecast**

After formal freeze, route live price/trade/depth observations only to the actual path audit and settlement record. Do not re-run or revise the stored probability.

**Step 5: Run lifecycle tests and verify GREEN**

Run the three commands from Step 2.

Expected: all lifecycle and settlement tests pass.

**Step 6: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/dual_shadow.rs src/crowd_entry/dual_shadow_recorder.rs src/crowd_entry/joint_path_recorder.rs tests/crowd_entry_joint_path_lifecycle.rs tests/crowd_entry_dual_shadow_state.rs tests/crowd_entry_dual_shadow_settlement.rs
git commit -m "feat: freeze complete ex-ante crowd path forecast"
```

### Task 6: Rebuild research artifact and verify release gates

**Files:**
- Modify only if required by schema: `src/research/crowd_entry_joint_path/report.rs`
- Generated, untracked, and preserved: `artifacts/crowd_entry/candidates/`
- Generated, untracked, and preserved: `artifacts/crowd_entry/joint_path_v6.json`

**Step 1: Run formatting and all focused suites**

Run:

```bash
cargo fmt --check
cargo test crowd_entry::path_monte_carlo
cargo test --test crowd_entry_joint_path_contract
cargo test --test crowd_entry_joint_path_input
cargo test --test crowd_entry_joint_path_dataset
cargo test --test crowd_entry_joint_path_monte_carlo
cargo test --test crowd_entry_joint_path_lifecycle
cargo test --test crowd_entry_joint_path_observability
cargo test --test crowd_entry_dual_shadow_state
cargo test --test crowd_entry_dual_shadow_settlement
```

Expected: all commands exit 0.

**Step 2: Run the full regression suite**

Run: `cargo test`

Expected: all tests pass with zero failures.

**Step 3: Rebuild and evaluate the candidate artifact**

Use the existing Crowd Entry joint-path training command documented by `crowd-entry-joint-path --help`. Preserve the previous candidate files. Report sample count, session/volatility coverage, fold count, raw/calibrated Brier, raw/calibrated Log Loss, v5 comparison, 0.25 baseline comparison, and exact rejection reasons.

Expected: the artifact may remain rejected when causal depth-behavior samples are insufficient. Do not weaken gates or label it formal merely because the logic is fixed.

**Step 4: Check repository scope**

Run:

```bash
git status --short
git diff --check
```

Expected: only planned source/test/docs changes plus the pre-existing untracked candidate artifact directories.

**Step 5: Final integration commit if report code changed**

```bash
git add src/research/crowd_entry_joint_path/report.rs
git commit -m "test: verify ex-ante crowd path release gates"
```
