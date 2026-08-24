# Path Risk V2 Live Feature Tape Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Record leakage-safe live Path Risk V2 features and settlements from the Liquidity aggregate-trade buffer, then evaluate the frozen coverage candidate in Future OOS.

**Architecture:** Put aggregate-trade feature math and protocol facts in trading-core, emit append-only feature and settlement tapes from trading-runtime, and consume them from trading-research without reverse dependencies. Prediction occurs when the feature row arrives; settlement is joined later and never changes the frozen model.

**Tech Stack:** Rust, serde, managed CSV, atomic JSON, recoverable process/file locks, clap, existing Liquidity aggregate-trade buffer, Python/Rust golden parity tests.

---

### Task 1: Shared aggregate-trade feature math

**Files:**
- Create: `crates/trading-core/src/path_risk_v2_features.rs`
- Modify: `crates/trading-core/src/lib.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/volatility.rs`
- Create: `tests/path_risk_v2_feature_math.rs`

Write failing hand-calculated tests for ordering, horizon bases, RV/semivariance/BPV/jump/quarticity, trade imbalance, range, volatility-of-volatility, stale observations and insufficient 180-second coverage. Implement model-neutral types and reuse them from research. Run focused tests and commit.

### Task 2: Python/Rust golden parity

**Files:**
- Create: `tests/fixtures/path_risk_v2_trade_golden_v1.json`
- Modify: `scripts/tests/test_binance_vision_replay.py`
- Modify: `tests/path_risk_v2_feature_math.rs`

Use one fixed aggregate-trade sequence and observation time. Assert every Python and Rust feature agrees within `1e-12`, including missing shorter horizons. Run both focused suites and commit.

### Task 3: Runtime feature-tape recorder

**Files:**
- Create: `crates/trading-runtime/src/path_risk_v2_feature_tape.rs`
- Modify: `crates/trading-runtime/src/lib.rs`
- Modify: `crates/trading-runtime/src/liquidity_engine_state.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/config/strategy.rs`
- Modify: `crates/trading-runtime/src/config.rs`
- Modify: `config.yaml`
- Create: `tests/path_risk_v2_feature_tape.rs`

TDD the M2/M3 lifecycle, exact-time causal cutoff, idempotent append, quality blockers, configurable paths and restart recovery. Recorder failure is surfaced as research recorder health but cannot stop Liquidity market data. Commit independently.

### Task 4: Runtime settlement tape

**Files:**
- Modify: `crates/trading-runtime/src/path_risk_v2_feature_tape.rs`
- Modify: `tests/path_risk_v2_feature_tape.rs`

TDD pending extrema accumulation, first timely T0+600 settlement, late/missing settlement, restart recovery, and duplicate prevention. Feature rows must already exist before any settlement row. Commit independently.

### Task 5: Future OOS consumer

**Files:**
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/persistence.rs`
- Create: `crates/trading-research/src/ten_minute_path_risk_v2/future_oos/report.rs`
- Modify: `crates/trading-research/src/ten_minute_path_risk_v2/mod.rs`
- Modify: `crates/trading-research/src/command_cli/subcommands.rs`
- Modify: `crates/trading-research/src/command_dispatch/ten_minute/path_risk.rs`
- Create: `tests/ten_minute_path_risk_v2_future_oos.rs`

TDD artifact freezing, prediction-before-settlement, state recovery, idempotent joins, raw/calibrated/regime metrics, sample gates and compact status. Refuse candidates without historical eligibility. Commit independently.

### Task 6: Launch wrapper and full verification

**Files:**
- Create: `scripts/start_ten_minute_path_risk_v2_future_oos.sh`
- Create: `tests/start_ten_minute_path_risk_v2_future_oos_script.rs`

Add the same lock, restart and Ctrl-C lifecycle used by other OOS wrappers. Run focused tests, Python parity, workspace checks and release builds. Start only research recording; do not enable formal trading.

