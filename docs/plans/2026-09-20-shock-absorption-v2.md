# Shock Absorption V2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the unstable response ratio and prefix-reversal label with a frozen conditional-median absorption residual and pressure-opposite direction in a separate V2 research candidate.

**Architecture:** Add pure V2 fitting and inference contracts to the research layer, train and evaluate them from the immutable historical dataset, freeze an auditable artifact, then add an isolated prospective OOS process reusing the current live market source and ledger lifecycle. V1 remains unchanged and readable.

**Tech Stack:** Rust, serde, deterministic quantile bins, existing atomic storage, managed realtime market source and observability.

---

### Task 1: Pure V2 feature and fit contract

**Files:**
- Create: `crates/trading-research/src/shock_absorption_v2.rs`
- Modify: `crates/trading-research/src/lib.rs`

1. Write failing tests proving zero/near-zero pressure cannot cause an infinite feature.
2. Write failing tests for deterministic bin fallback and frozen artifact validation.
3. Implement aligned move, conditional-median bins, residual thresholds and direction inference.
4. Run focused tests.

### Task 2: Historical training and evaluation

**Files:**
- Create: `crates/trading-research/src/bin/train_shock_absorption_v2.rs`

1. Write fixture tests for unique cutoff selection and train-only fitting.
2. Load the immutable historical dataset and select the five-minute row per cutoff.
3. Fit on train, evaluate train/validation/test without retuning, and publish artifact plus report atomically.
4. Verify source hashes and cutoff clocks.

### Task 3: V2 Future OOS

**Files:**
- Create: `crates/trading-research/src/shock_absorption_v2_oos.rs`
- Create: `crates/trading-research/src/bin/shock_absorption_v2_oos.rs`
- Create: `scripts/start_shock_absorption_v2_oos_live.sh`

1. Write failing tests for pressure-opposite direction, prospective admission, settlement and restart recovery.
2. Reuse the live aggTrade source and multi-scale sidecar without opening another market connection.
3. Persist separate V2 observations, settlements, rejections and report.
4. Keep the interactive CLI on one updating line.

### Task 4: Verification

1. Run focused and crate tests, formatting, binary checks, launcher syntax and architecture gates.
2. Train the artifact and audit split support and metrics.
3. Validate the one-command launcher without stopping the current V1 process.
4. Report mathematical changes and limitations; do not promote the candidate to trading.
