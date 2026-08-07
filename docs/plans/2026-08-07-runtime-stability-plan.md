# Runtime Stability Improvements Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Apply the approved runtime stability design without changing Poly/Fair/Fusion model behavior.

**Architecture:** Keep settlement maintenance behind the existing store/dispatcher boundary, keep volume readiness in liquidity feature construction, and keep seed retry/health reporting in the liquidity engine/service layers. Add configuration validation at the `Config::load` boundary and use the existing report scheduler rather than adding a second scheduler.

**Tech Stack:** Rust, Tokio, rusqlite, serde_yaml, shell report workers, Cargo tests.

---

### Task 1: Settlement safety

**Files:** `src/settlement/schema.rs`, `src/settlement/store.rs`, `src/settlement/health.rs`, settlement tests.

- Add the partial acknowledgement index and retention configuration.
- Add a conservative cleanup API and background invocation.
- Replace startup full scans with indexed/cheap counts.
- Add tests for index presence, cleanup eligibility, and health query behavior.

### Task 2: Volume profile qualification

**Files:** `src/liquidity/monitor.rs`, `src/alpha/liquidity.rs`, monitor/alpha tests.

- Define a minimum coverage rule per requested horizon.
- Require that rule for `ready` and Alpha usability.
- Add warmup and full-window tests proving 1h data is not treated as 10m evidence.

### Task 3: Binance seed and liquidation health

**Files:** `src/liquidity/engine/mod.rs`, `src/liquidity/service/contracts.rs`, `src/liquidity/service/mod.rs`, liquidity tests.

- Add bounded background retry for historical candle seed.
- Expose liquidation feed freshness separately from the core feed gate.
- Add tests for retry scheduling and missing liquidation diagnostics.

### Task 4: Semantic config and reports

**Files:** `src/config.rs`, config tests, report scheduler scripts/modules.

- Validate numeric/path/stage invariants after YAML parsing.
- Wire daily/risk report generation to the existing scheduler and persist failure context.
- Add invalid-config and failure-record tests.

### Task 5: Verification

- Run focused tests for each task.
- Run `cargo fmt --check` and `cargo test --all-targets`.
- Review the diff and confirm no Poly/Fair/Fusion model files or user-owned Liquidity changes were changed.
