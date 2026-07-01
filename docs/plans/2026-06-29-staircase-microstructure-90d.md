# Staircase 90-Day Microstructure Validation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a reproducible 90-day historical microstructure dataset and use it to validate the research-only staircase long/short Alpha rules with real CVD, OI, liquidation coverage, and order-book volume.

**Architecture:** A standalone backfill script reads official Binance archives and emits one compact, source-labelled record per minute. Rust owns the typed cache, as-of alignment, missing-data semantics, and research report. Historical liquidation values are optional: unavailable minutes remain missing rather than becoming zero, while the existing live event tape can contribute only inside its actual timestamp coverage.

**Tech Stack:** Python standard library archive ingestion, Binance public archives, Rust/serde, existing `AlphaRegistry`, cache-backed research tests.

---

### Task 1: Define the minute microstructure contract

**Files:**
- Create: `src/research/microstructure.rs`
- Create: `src/research/mod.rs`
- Modify: `src/lib.rs`
- Test: `tests/microstructure_research.rs`

1. Write failing tests for JSONL loading, timestamp deduplication, and explicit missing liquidation/order-book fields.
2. Run `cargo test --test microstructure_research -- microstructure_cache` and verify failure because the module does not exist.
3. Add `HistoricalMicrostructureMinute` with timestamp, CVD buy/sell/net volume, OI level/change, optional liquidation totals/event count, optional bid/ask depth and imbalance, plus source/coverage flags.
4. Add `HistoricalMicrostructureCache` with sorted loading and exact-minute/as-of lookup bounded by freshness.
5. Re-run the focused tests.

### Task 2: Build the 90-day official archive backfill

**Files:**
- Create: `scripts/backfill_microstructure_90d.py`
- Create: `scripts/backfill_microstructure_90d.sh`
- Test: `tests/microstructure_backfill_script.rs`

1. Write failing parser fixture tests for futures kline taker-buy volume, metrics OI rows, and book-depth rows.
2. Verify the parser tests fail before implementation.
3. Download daily/monthly Binance archives with checksum-aware caching and bounded concurrency.
4. Derive 1m CVD as `taker_buy_base - (total_base - taker_buy_base)` from official futures 1m kline fields; record both sides as well as net flow.
5. Align 5m metrics OI to minute buckets without future leakage.
6. Aggregate available book-depth snapshots into bid/ask notional, imbalance, and sample count.
7. Merge existing liquidation tape only where its timestamps overlap; otherwise write `null` with `liquidation_available=false`.
8. Stream compact JSONL to `.cache/research/microstructure_BTCUSDT_1m_90d.jsonl`; never retain expanded CSV files.
9. Add `--start`, `--end`, `--days`, `--refresh`, and `--jobs` options and print coverage/missing-source diagnostics.

### Task 3: Add microstructure feature filters without changing live behavior

**Files:**
- Modify: `tests/staircase_research.rs`
- Test: `tests/microstructure_research.rs`

1. Write failing tests for causal alignment: a signal at minute T may use only records with `ts <= T`.
2. Add research-only derived states: CVD direction/acceleration, OI change regime, liquidation support/counterflow when available, and depth imbalance when available.
3. Keep every factor nullable and expose per-factor sample coverage.
4. Do not add these filters to `config.yaml` live or paper registries.

### Task 4: Run incremental and combined validation

**Files:**
- Modify: `tests/staircase_research.rs`
- Create: `artifacts/research_runs/2026-06-29-staircase-microstructure-90d.json`

1. Run baseline K-only results on the identical 90-day interval.
2. Run one-factor ablations: CVD only, OI only, liquidation only where covered, and depth only where covered.
3. Run combined filters only after reporting each factor independently.
4. Report long and short separately with signal count, 10m directional win rate, `+0.8R before -1R`, expectancy, first/second half split, and data coverage.
5. Reject any result with future leakage, missing values treated as zero, or insufficient effective samples.

### Task 5: Verification

1. Run focused parser/cache/alignment tests.
2. Run the ignored 90-day research test with `--nocapture`.
3. Run `cargo fmt --check` and `git diff --check`.
4. Run `cargo test` and record the actual test count.
5. Keep both staircase rules in `research` regardless of outcome; promotion requires a separate decision.
