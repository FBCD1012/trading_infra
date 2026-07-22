# Ten-Minute Pricing V1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a versioned, legacy-independent ten-minute event-contract feature and pricing pipeline that runs in Research/Shadow without changing current Live or Paper behavior.

**Architecture:** Build base features in `features`, project order-book facts from `liquidity`, assemble and price the context in `alpha`, and persist research samples and 600-second markouts in `app`. Preserve legacy fields for schema and strategy compatibility, while tests enforce that the new pricing model cannot consume them.

**Tech Stack:** Rust, serde, chrono, existing rolling buffers, existing liquidity service contracts, existing CSV runtime recorder and pending-markout infrastructure.

---

### Task 1: Versioned pricing domain types

**Files:**
- Create: `src/features/ten_minute_pricing.rs`
- Modify: `src/features/mod.rs`
- Modify: `src/types.rs`
- Test: `src/features/ten_minute_pricing.rs`

1. Write failing tests for contract geometry, remaining seconds, realized volatility, semivariance, excursions, and invalid inputs.
2. Run the focused tests and verify they fail because the new API is missing.
3. Add `TenMinuteBaseFeaturesV1` and its pure builder.
4. Add a defaulted `ten_minute_pricing` field to `FeatureSnapshot` without changing legacy fields.
5. Run focused tests and serde compatibility tests.

### Task 2: Build base pricing features at runtime

**Files:**
- Modify: `src/features/engine.rs`
- Test: `src/features/engine.rs`

1. Write failing tests proving the builder uses the event window open as strike and does not use EMA/RSI/Williams/Supertrend values.
2. Populate geometry, multi-scale return, volatility, path, spot/perpetual, and OI fields.
3. Keep the existing legacy feature construction unchanged.
4. Run focused feature tests.

### Task 3: Project order-book pricing features

**Files:**
- Create: `src/alpha/ten_minute_pricing.rs`
- Modify: `src/alpha/mod.rs`
- Modify: `src/types.rs`
- Test: `src/alpha/ten_minute_pricing.rs`

1. Write failing tests for flow-window projection, depth imbalance, absorption, refill, vacuum, liquidation, and stale-data blockers.
2. Add `TenMinuteOrderBookFeaturesV1`, `TenMinuteCrossMarketFeaturesV1`, and `TenMinutePricingContextV1`.
3. Project available values from `LiquidityApiSnapshotV1` without inventing unavailable values.
4. Keep unsupported MLOFI and queue-hazard fields optional until their online aggregators are available.
5. Run focused tests.

### Task 4: Structural probability and event-contract EV

**Files:**
- Modify: `src/alpha/ten_minute_pricing.rs`
- Test: `src/alpha/ten_minute_pricing.rs`

1. Write failing tests for monotonic probability versus strike distance, convergence near expiry, direction symmetry, uncertainty blockers, and `+0.8/-1R` EV.
2. Implement the structural normal-CDF benchmark from `z_to_strike`.
3. Return probability, directional probability, EV, model version, readiness, and blockers.
4. Do not produce a Paper or Live `AlphaSignal`.

### Task 5: Research samples and 600-second settlements

**Files:**
- Create: `src/app/ten_minute_pricing.rs`
- Modify: `src/app.rs`
- Modify: `src/app/runtime.rs`
- Modify: `src/config/research.rs`
- Modify: `config.yaml`
- Test: `src/app/tests/ten_minute_pricing.rs`

1. Write failing tests for stable sample IDs, strict as-of context, pending persistence, restart recovery, settlement lag, and fixed payoff.
2. Reuse the runtime recorder and pending markout infrastructure.
3. Add configurable sample, markout, and pending paths.
4. Record shadow observations on an independent cadence without registering existing Alpha rules.
5. Run focused app and config tests.

### Task 6: Research report and promotion evidence

**Files:**
- Create: `src/research/ten_minute_pricing.rs`
- Modify: `src/research/mod.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Test: `tests/ten_minute_pricing_research.rs`

1. Write failing tests for chronological split, independent event clustering, Brier score, log loss, ECE, event-contract EV, two-hour windows, and block-bootstrap intervals.
2. Add a CLI report command that reads the new schema only.
3. Reject legacy or incomplete schemas from formal conclusions.
4. Write compressed JSON reports through existing storage infrastructure.
5. Run focused integration tests.

### Task 7: Regression verification and migration documentation

**Files:**
- Modify: `README.md`
- Modify: `docs/plans/2026-07-22-ten-minute-pricing-v1-design.md`

1. Confirm existing Live/Paper rule lists and matching tests are unchanged.
2. Run `cargo fmt --check` and the focused suites.
3. Run full `cargo test`.
4. Document startup, output paths, readiness blockers, and manual promotion rules.

