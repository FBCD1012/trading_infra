# Adaptive Polymarket Discovery Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add configurable low-frequency Gamma discovery with short high-frequency windows around 5m/15m contract rollovers.

**Architecture:** A pure helper computes the next discovery delay from UTC epoch seconds, configured market horizons, and rollover windows. The background discovery worker replaces its fixed interval with a dynamic sleep and recomputes the delay after every pass.

**Tech Stack:** Rust, Tokio, Serde YAML, Cargo tests.

---

### Task 1: Configuration Contract

**Files:**
- Modify: `src/config/polymarket.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`

1. Add failing assertions for normal interval 60 seconds, rollover interval 5 seconds, lead 45 seconds, and grace 30 seconds.
2. Run `cargo test config::tests::sample_config_controls_polymarket_runtime_paths_and_timing` and confirm failure.
3. Add Serde-defaulted fields and defaults to `PolymarketConfig`.
4. Update `config.yaml` and rerun the focused configuration tests.

### Task 2: Adaptive Scheduling Function

**Files:**
- Modify: `src/app/polymarket_probability.rs`
- Modify: `src/app/polymarket_probability/tests.rs`

1. Add failing unit tests for ordinary, pre-boundary, post-boundary, and disabled-window times.
2. Run the focused tests and confirm the helper is missing.
3. Implement a pure `discovery_delay_secs` helper that checks every configured horizon and clamps intervals to at least five seconds.
4. Rerun focused tests and confirm they pass.

### Task 3: Dynamic Worker Integration

**Files:**
- Modify: `src/app/polymarket_probability.rs`

1. Replace the fixed Tokio interval in `run_discovery_worker` with a loop that sleeps for the computed delay, performs discovery, sends the result, and recomputes.
2. Run all Polymarket tests.
3. Run `cargo fmt --check`, `git diff --check`, and the full `cargo test` suite.
4. Commit the implementation.
