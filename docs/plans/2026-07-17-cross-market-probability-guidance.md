# Cross-Market Probability Guidance Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build the research-only `XPA-10M` calibrated cross-market probability guidance strategy with Polymarket directional and BTC target-price context, realtime order-book validation, and strict 600-second outcome tracking.

**Architecture:** Keep probability and state evaluation pure in `alpha`, while `app` owns as-of file reads, discovery metadata, persistence, settlement, and terminal output. Reuse the existing Polymarket quote snapshot, shared CSV writer, storage rotation, event-contract payoff, liquidity snapshot, and SLO facilities. Existing live Alpha rules and paper registration remain unchanged.

**Tech Stack:** Rust, Tokio, Serde, Reqwest, existing Binance liquidity contracts, Gamma/CLOB public APIs, append-only CSV/JSON persistence.

---

### Task 1: Add pure probability and state domain

**Files:**
- Create: `src/alpha/cross_market_probability.rs`
- Modify: `src/alpha/mod.rs`
- Create: `tests/cross_market_probability.rs`

**Step 1: Write failing tests**

Cover binary probability normalization, fixed `+0.8R/-1R` EV, positive and negative edge, insufficient-history calibration, consensus follow, divergence watch, confirmed contrarian, stale data, absorption, and non-execution-grade rejection.

**Step 2: Verify RED**

Run: `cargo test --test cross_market_probability`

Expected: FAIL because the cross-market module and types do not exist.

**Step 3: Implement the minimum pure API**

Add `CrossMarketAction`, `CrossMarketState`, `ProbabilityEstimate`, `ProbabilityQuality`, `OrderBookEvidence`, `CrossMarketInput`, `CrossMarketThresholds`, and `evaluate_cross_market_probability`. Keep all network and file access out of this module.

**Step 4: Verify GREEN**

Run: `cargo test --test cross_market_probability`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/cross_market_probability.rs src/alpha/mod.rs tests/cross_market_probability.rs
git commit -m "feat: add cross-market probability evaluator"
```

### Task 2: Add target-market metadata and ladder validation

**Files:**
- Modify: `src/app/polymarket_probability.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`

**Step 1: Write failing module tests**

Add parser fixtures for terminal-above, terminal-below, touch-above, and touch-below BTC questions. Test strike extraction, expiry parsing, target type separation, irrelevant-market rejection, relevance ranking, and monotonic target-ladder validation.

**Step 2: Verify RED**

Run: `cargo test app::polymarket_probability::tests::target_`

Expected: FAIL because target discovery metadata is absent.

**Step 3: Implement discovery configuration and metadata**

Add configurable public Gamma target discovery, a maximum relevant target count, expiry alignment limits, refresh interval, and target metadata in the resolved-assets snapshot. Preserve deserialization compatibility for existing v1 resolved snapshots.

**Step 4: Verify GREEN**

Run: `cargo test app::polymarket_probability::tests::target_ config::tests::polymarket`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/polymarket_probability.rs src/config.rs config.yaml
git commit -m "feat: discover BTC probability target markets"
```

### Task 3: Add no-lookahead hierarchical fair probability estimator

**Files:**
- Modify: `src/alpha/cross_market_probability.rs`
- Modify: `tests/cross_market_probability.rs`

**Step 1: Write failing tests**

Test that records settling after the decision timestamp are excluded, event clusters are independent, exact sparse groups back off to broader groups, Beta-style shrinkage prevents `n=1` from producing 0% or 100%, and estimator provenance reports sample count and backoff level.

**Step 2: Verify RED**

Run: `cargo test --test cross_market_probability estimator_`

Expected: FAIL because the estimator is absent.

**Step 3: Implement estimator**

Add settled observation types and a deterministic hierarchy: market/direction, Alpha/direction, flow, CVD/depth, then VP/regime. Train only from observations whose actual settlement time is no later than the evaluation timestamp.

**Step 4: Verify GREEN**

Run: `cargo test --test cross_market_probability estimator_`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/cross_market_probability.rs tests/cross_market_probability.rs
git commit -m "feat: estimate no-lookahead fair probabilities"
```

### Task 4: Add calibrated external 10-minute consensus

**Files:**
- Modify: `src/alpha/cross_market_probability.rs`
- Modify: `tests/cross_market_probability.rs`

**Step 1: Write failing tests**

Cover paired 5m and 15m normalization, remaining-time weighting, separation of terminal and touch targets, rejection of crossed or stale quotes, falling extreme consensus, and calibration readiness.

**Step 2: Verify RED**

Run: `cargo test --test cross_market_probability consensus_`

Expected: FAIL because consensus calibration is absent.

**Step 3: Implement consensus feature builder and calibrator**

Build time-aware features from directional contracts and target ladders. Fit and apply the calibrator only from previously settled observations; return `CALIBRATING` until the configured independent-sample threshold is met.

**Step 4: Verify GREEN**

Run: `cargo test --test cross_market_probability consensus_`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/cross_market_probability.rs tests/cross_market_probability.rs
git commit -m "feat: calibrate ten-minute market consensus"
```

### Task 5: Add runtime guidance collector and persistence

**Files:**
- Create: `src/app/cross_market_probability.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/runtime.rs`
- Modify: `src/app/scan.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Modify: `src/app/tests/helpers.rs`
- Create: `src/app/tests/cross_market_probability.rs`
- Modify: `src/app/tests.rs`

**Step 1: Write failing app tests**

Cover as-of quote selection, quote age, one active guidance sample per state/direction, pending persistence, restart restoration, exact target and actual settlement timestamps, lag measurement, stale settlement rejection, shared CSV schema behavior, compressed rotation, and SLO recording on write failure.

**Step 2: Verify RED**

Run: `cargo test app::tests::cross_market_probability`

Expected: FAIL because the collector is absent.

**Step 3: Implement collector**

Read the versioned Poly snapshots and resolved asset catalog, assemble aligned directional and target context, derive order-book evidence from the existing liquidity snapshot, evaluate `XPA-10M`, append decision rows, persist pending outcomes, and settle after 600 seconds. Emit terminal text only for candidate state transitions and settlements.

**Step 4: Wire runtime safely**

Initialize the collector in bootstrap, observe it after fresh liquidity/Alpha decisions, and settle it from realtime liquidity updates. Do not alter `AlphaRegistry`, existing paper registration, or live selection.

**Step 5: Verify GREEN**

Run: `cargo test app::tests::cross_market_probability`

Expected: PASS.

**Step 6: Commit**

```bash
git add src/app/cross_market_probability.rs src/app.rs src/app/bootstrap.rs src/app/runtime.rs src/app/scan.rs src/config.rs config.yaml src/app/tests.rs src/app/tests/helpers.rs src/app/tests/cross_market_probability.rs
git commit -m "feat: collect cross-market guidance outcomes"
```

### Task 6: Add out-of-sample research report

**Files:**
- Create: `src/research/cross_market_probability.rs`
- Modify: `src/research/mod.rs`
- Modify: `src/main.rs`
- Create: `tests/cross_market_probability_report.rs`
- Modify: `scripts/start_clean_research.sh`

**Step 1: Write failing report tests**

Cover time-ordered train/validation split, 10-minute event clustering, confidence interval fields, edge versus baseline, positive-edge window share, state/action groups, and gzip artifact output.

**Step 2: Verify RED**

Run: `cargo test --test cross_market_probability_report`

Expected: FAIL because the report API and command are absent.

**Step 3: Implement report and CLI**

Add a report command that reads only settled v1 rows, excludes late outcomes, uses time-ordered validation, and writes a compressed JSON artifact under the configured research directory. Include the output paths in the clean research startup summary.

**Step 4: Verify GREEN**

Run: `cargo test --test cross_market_probability_report`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/cross_market_probability.rs src/research/mod.rs src/main.rs tests/cross_market_probability_report.rs scripts/start_clean_research.sh
git commit -m "feat: report cross-market probability edge"
```

### Task 7: Full verification and real research smoke test

**Files:**
- Modify if needed: `README.md`

**Step 1: Format and run the complete suite**

Run: `cargo fmt --check && cargo test`

Expected: all tests pass with no new warnings.

**Step 2: Run a local dry-run smoke test**

Run the clean research launcher long enough to confirm target discovery, fresh Poly snapshots, guidance CSV creation, pending persistence, and no change to live Alpha selection. Do not claim a settled EV result until a real 600-second outcome exists.

**Step 3: Inspect generated schemas and SLO**

Confirm the signal CSV header, pending JSON target time, resolved target metadata, quote ages, and absence of new storage/feed drops.

**Step 4: Document behavior**

Add concise README instructions labeling `XPA-10M` as research guidance, not arbitrage execution or guaranteed profit.

**Step 5: Commit**

```bash
git add README.md
git commit -m "docs: document cross-market probability research"
```
