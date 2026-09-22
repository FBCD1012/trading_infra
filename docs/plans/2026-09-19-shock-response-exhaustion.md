# Shock–Response–Exhaustion Research Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a causal offline BTCUSDT experiment that tests whether short-horizon trade shocks and price-response decay identify post-shock reversal risk better than price path alone.

**Architecture:** Add pure feature/state contracts to `trading-research`, reuse the verified Binance Vision archive reader in `trading-infra`, and expose one research-only CLI that emits immutable dataset, OOF predictions, models, and reports. Keep archive range-depth separate from reconstructed trade pressure and fail closed on every causal/data-quality violation.

**Tech Stack:** Rust 2024, existing `trading-core` probability metrics, `trading-infra` verified ZIP/CSV storage, serde JSONL, chrono, deterministic rolling folds and UTC-day block bootstrap.

---

### Task 1: Freeze event-window and label contracts

**Files:**
- Create: `crates/trading-research/src/shock_response.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: inline tests in `crates/trading-research/src/shock_response.rs`

**Steps:**
1. Write failing tests proving a trade after the observation cutoff cannot change 5/15/30-second features or state.
2. Add typed `TradeEvent`, `DepthContext`, `Observation`, `HorizonLabel`, and rejection enums.
3. Require sorted unique aggregate IDs/timestamps, positive price/quantity, exact half-open intervals, and future-free labels.
4. Run `cargo test -p trading-research shock_response::tests -- --nocapture`; expect all focused tests to pass.
5. Stage only these scoped files for a commit when repository commit authority is explicitly granted.

### Task 2: Implement trade shock and response features

**Files:**
- Modify: `crates/trading-research/src/shock_response.rs`

**Steps:**
1. Write failing golden tests for buyer/seller initiated quote volume, net-pressure share, arrivals, mean/top-tail size, acceleration, price displacement, path length and response efficiency.
2. Implement 5/15/30-second features without resampling future events.
3. Represent unavailable/zero-denominator measures explicitly; never convert missing values to zero.
4. Add invariance tests for splitting one aggregate trade into equivalent same-time child trades where the statistic should remain invariant.
5. Run focused tests and record the exact count.

### Task 3: Join range-depth context conservatively

**Files:**
- Modify: `crates/trading-research/src/shock_response.rs`
- Reuse: `crates/trading-research/src/bin/vision_liquidity_path.rs`

**Steps:**
1. Write failing tests for prior-only depth selection, maximum age, complete ±20/100/200bps bands and cumulative-band monotonicity.
2. Extract/reuse parsing logic without introducing a runtime dependency.
3. Compute opposing-side capacity, imbalance and capacity change; call them range-depth features, never cancel/refresh features.
4. Run focused tests and ensure malformed/late snapshots reject the observation.

### Task 4: Fit causal state thresholds and classify states

**Files:**
- Modify: `crates/trading-research/src/shock_response.rs`

**Steps:**
1. Write failing tests showing thresholds depend only on training observations and remain frozen for later rows.
2. Fit robust training quantiles for significant pressure and response change with minimum-state support.
3. Implement `CONTINUATION`, `EXHAUSTION_ABSORPTION`, `COUNTER_SWEEP_CONFIRMED`, and `NOISY_LOW_EFFICIENCY` with an auditable reason payload.
4. Verify deterministic results under repeated execution and reject undersized training folds.

### Task 5: Build immutable dataset and rolling OOF CLI

**Files:**
- Create: `crates/trading-research/src/bin/shock_response_exhaustion.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: inline CLI contract tests or a focused integration test under `crates/trading-research/tests/`

**Steps:**
1. Write a failing fixture test for archive verification, phase identity and ten-minute embargo.
2. Reuse cached BTCUSDT `aggTrades`, `klines/1m`, and `bookDepth` for the fixed date range.
3. Emit `dataset.jsonl`, `folds.json`, source SHA manifest and rejection counts into a new output directory only.
4. Record source tier, binary/build SHA, protocol version, training cutoff and online-availability warning on every prediction.
5. Run the small fixture end-to-end and prove zero cutoff violations and unique event/phase/horizon keys.

### Task 6: Compare fixed candidate models

**Files:**
- Modify: `crates/trading-research/src/shock_response.rs`
- Modify: `crates/trading-research/src/bin/shock_response_exhaustion.rs`

**Steps:**
1. Write failing tests for identical-event metrics and state-conditional smoothed probabilities.
2. Freeze four candidates: price path, path+shock, path+shock+range-depth, and state-conditional model.
3. Produce 2/5/10-minute reversal/continuation metrics plus MAE/MFE profiles and paired UTC-day bootstrap deltas.
4. Explicitly report state support by split/volatility/day and refuse probability metrics for unsupported states.
5. Verify the report is `research_only`, `future_oos=false`, `actionable=false`, and `release_ready=false`.

### Task 7: Run full cached experiment and document findings

**Files:**
- Create: `docs/research/shock-response-exhaustion-2026-09-19.md`
- Modify: `docs/operations/historical-joint-replay.md` only if the new command belongs in that operator guide.

**Steps:**
1. Build the research binary in release mode.
2. Run once against the existing verified cache into a new immutable research-run directory.
3. Audit source counts, rejects, cutoff violations, state support, per-horizon metrics and bootstrap intervals.
4. Document negative results as negative results; do not tune thresholds or features after viewing the protected segment.
5. Preserve the existing live binary and frozen-model hashes and report them after the run.

### Task 8: Final verification

**Steps:**
1. Run `cargo fmt --all -- --check`.
2. Run focused shock-response tests and `cargo test --release -p trading-research --lib`.
3. Run `cargo check -p trading-research --all-targets`.
4. Run the architecture-boundary suite and `git diff --check` on scoped files.
5. Compare live binary/frozen-model hashes with their pre-task values; do not commit, push, restart, or promote without explicit authority.
