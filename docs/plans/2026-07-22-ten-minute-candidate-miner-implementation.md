# Ten-Minute Candidate Miner Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a persistent, time-ordered candidate miner for ten-minute pricing features and connect it to the existing two-hour research watcher.

**Architecture:** Extend the ten-minute markout loader with optional typed context, then add an isolated candidate-mining module with immutable bin calibration, constrained predicate generation, FDR-aware evidence, and post-freeze validation state. Add a CLI update command and invoke it from the existing research watcher without changing Alpha registration.

**Tech Stack:** Rust, Serde, Clap, CSV/JSON persistence, deterministic statistics, Bash watcher integration.

---

### Task 1: Load typed candidate context

**Files:**
- Modify: `src/research/ten_minute_pricing.rs`

1. Write tests showing `context_json` is parsed when present and remains optional for the probability report.
2. Run the focused tests and confirm the new assertions fail.
3. Add an optional `TenMinutePricingContextV1` field to `PricingMarkoutRecord` and parse it safely.
4. Run focused tests and confirm they pass.

### Task 2: Calibrate immutable feature bins

**Files:**
- Create: `src/research/ten_minute_candidates/mod.rs`
- Create: `src/research/ten_minute_candidates/features.rs`
- Modify: `src/research/mod.rs`

1. Write tests for chronological calibration, quantile boundaries, missing feature handling, and stable bin hashes.
2. Confirm tests fail because the module/API does not exist.
3. Implement flattened observations and immutable numeric/categorical predicates.
4. Confirm focused tests pass.

### Task 3: Generate constrained candidates and evidence

**Files:**
- Create: `src/research/ten_minute_candidates/mining.rs`

1. Write tests for one/two predicate combinations, event-cluster deduplication, Up/Down/Flat payoff, trigger-phase matched controls, generation-time capacity rejection, Fisher exact tests, and BY-FDR ordering.
2. Confirm RED.
3. Implement the smallest generator and evidence builder that satisfies the tests.
4. Confirm GREEN and refactor without changing behavior.

### Task 4: Persist discovery and frozen validation state

**Files:**
- Create: `src/research/ten_minute_candidates/state.rs`
- Modify: `src/config/research.rs`
- Modify: `src/config.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`

1. Write tests for calibration exclusion, immutable bins, duplicate-window idempotence, nomination, post-freeze-only validation, review, rejection, and forbidden auto-registration.
2. Confirm RED.
3. Implement versioned state, lock, atomic persistence, and configurable thresholds.
4. Confirm focused tests pass.

### Task 5: Add CLI and watcher integration

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/start_services_script.rs`

1. Write CLI parsing and watcher wiring tests first.
2. Confirm RED.
3. Add `ten-minute-candidate-update` and invoke it after each finalized two-hour window.
4. Keep miner failures isolated from market-data collection and existing discovery.
5. Confirm focused tests pass.

### Task 6: Verify end to end

**Files:**
- Modify: `README.md`

1. Document states, outputs, and the no-auto-registration guarantee.
2. Run `cargo fmt --check`.
3. Run focused candidate tests.
4. Run `cargo test`.
5. Run `cargo build --release`.
6. Run one local candidate update against current markouts and verify state/report output without altering Live or Paper.
