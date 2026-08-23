# Binance Vision Ten-Minute Historical Replay Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build and audit an isolated seven-day Binance Vision historical replay dataset for M2, M3, and paired M4 research inputs.

**Architecture:** A Python research ingestion layer reuses the repository's Binance Vision archive conventions and emits an immutable reconstructed dataset plus provenance manifest. The replay math mirrors the Rust ten-minute feature formulas, while overlap auditing compares reconstructed rows with the exact live feature ledger without writing into Future OOS.

**Tech Stack:** Python 3 standard library, Binance Vision ZIP/CSV archives, Rust golden fixtures, unittest, Cargo tests.

---

### Task 1: Define archive and replay contracts

**Files:**
- Create: `scripts/lib/binance_vision_replay.py`
- Create: `scripts/tests/test_binance_vision_replay.py`

**Steps:**

1. Write failing parser tests for header/no-header aggregate trades, timestamp normalization, checksum mismatch, ordered deduplication and causal lookup.
2. Run `python3 scripts/tests/test_binance_vision_replay.py` and verify the tests fail because the module is missing.
3. Implement immutable aggregate-trade and kline records, archive naming, checksum verification and ZIP parsing.
4. Run the focused tests and require PASS.

### Task 2: Reconstruct fixed ten-minute M2/M3 events

**Files:**
- Modify: `scripts/lib/binance_vision_replay.py`
- Modify: `scripts/tests/test_binance_vision_replay.py`

**Steps:**

1. Add failing tests proving exact T0/M2/M3/T0+600 boundaries, no future leakage, 2-second snapshot gate, 5-second settlement gate, FLAT rejection and 60-second momentum.
2. Add a golden fixture matching the Rust remaining-volatility and Z formula.
3. Implement reconstruction and explicit rejection counters.
4. Run Python focused tests and `cargo test --test ten_minute_m2_dataset`.

### Task 3: Persist immutable isolated artifacts

**Files:**
- Create: `scripts/build_ten_minute_binance_vision_replay.py`
- Modify: `scripts/tests/test_binance_vision_replay.py`
- Modify: `tests/start_services_script.rs`

**Steps:**

1. Add failing tests for output refusal on non-empty directories, deterministic hashes, exact schemas and no writes to live OOS paths.
2. Implement the seven-day CLI with explicit start/end, archive directory, live ledger and output directory.
3. Emit manifest, CSV, JSON dataset and audit report through a staging directory followed by atomic rename.
4. Add launcher syntax/ownership coverage and run focused tests.

### Task 4: Audit against exact live overlap

**Files:**
- Modify: `scripts/lib/binance_vision_replay.py`
- Modify: `scripts/tests/test_binance_vision_replay.py`

**Steps:**

1. Add failing tests for common-event pairing, phase-level error metrics, 100% label/boundary gates and insufficient-overlap blocking.
2. Implement audit metrics and hard blockers without converting reconstructed rows to exact quality.
3. Run the focused tests and verify a deliberately mismatched label blocks promotion.

### Task 5: Run the seven-day pilot

**Files:**
- No source changes expected.

**Steps:**

1. Select the latest seven complete UTC dates covered by both Binance Vision and the live feature ledger.
2. Download missing BTCUSDT USD-M aggregate-trade archives into the existing shared archive cache and verify checksums.
3. Build the isolated replay artifact under `artifacts/research_runs/`.
4. Inspect coverage, rejection reasons and overlap metrics.
5. Stop if any hard blocker remains; do not expand to 90 days or train.

### Task 6: Regression and commit

**Files:**
- No source changes expected.

**Steps:**

1. Run `python3 scripts/tests/test_binance_vision_replay.py`.
2. Run `cargo fmt --check`.
3. Run `cargo test --workspace --all-targets`.
4. Verify Git diff, artifact isolation and unchanged live OOS hashes.
5. Commit implementation and report whether the 7-day audit qualifies for 90-day expansion.
