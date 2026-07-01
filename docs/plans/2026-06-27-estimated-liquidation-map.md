# Estimated Liquidation Map Implementation Plan

> **For Codex:** Implement with test-driven development and keep the estimator outside Alpha decisions.

**Goal:** Produce price-banded estimates of future long/short liquidation exposure from public Binance market data.

**Architecture:** Add a pure `liquidation_map` estimator that consumes current price, OI, funding/basis, 35K structure, flow, and volume-profile anchors. It distributes exposure across configurable leverage buckets, projects approximate liquidation prices, aggregates them into 10bps bands, and emits confidence plus source diagnostics. Runtime attaches the result to its liquidity monitor snapshot for display and paper research; Alpha matching remains unchanged.

**Tech Stack:** Rust, serde, existing feature snapshots and liquidity monitor contracts.

---

### Task 1: Domain model and leverage projection

Create `src/liquidation_map.rs` with input, band, map, confidence, and leverage-bucket types. Test long bands below entry, short bands above entry, deterministic binning, and empty-OI behavior.

### Task 2: Exposure estimator

Use OI notional as the scale anchor. Build entry anchors from VP POC/value-area/HVN plus 35K range points. Use funding, futures/spot basis, OI change, window return, CVD, and depth pressure only as bounded crowding multipliers. Aggregate `5x/10x/20x/50x/100x` projections into 10bps bands and rank magnets by estimated USDT exposure.

### Task 3: Runtime integration

Add an optional estimated map to `MonitorSnapshot`. During each 500ms Alpha evaluation, calculate the map from the latest OI/funding/features and triggering liquidity snapshot, then attach it to both monitor views. Do not change Alpha matching or liquidity confirmation.

### Task 4: Presentation and research output

Display the strongest lower-long and upper-short bands on confirmed live Alpha output. Detailed paper JSON captures the full map. Every label must say estimated and include confidence.

### Task 5: Verification

Run estimator tests, Alpha/liquidity contract tests, `cargo fmt --check`, and full `cargo test`.
