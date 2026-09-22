# Historical liquidity/path mapping implementation plan

**Goal:** Rust offline comparison of closed 1m BTCUSDT perpetual paths with causally aligned public aggregate depth, 2026-06-01 through 2026-09-16 inclusive.

**Architecture:** A dedicated trading-research binary downloads immutable daily archives/checksums via curl, reuses Infra checksum-verified CSV reader, builds phase120/180 rows, fits existing regularized logistic training and persists inspectable JSONL/report. No runtime/source/model changes or live promotion. Download with four bounded archive-only workers, bounded retries, cache reuse; no trading REST calls. No commits requested.

**Tech stack:** Existing Rust clap, chrono, serde, Infra archives, core metrics/logistic and research logistic wrapper; no new dependencies.

1. Add failing causal-join test in `crates/trading-research/src/bin/vision_liquidity_path.rs`: future snapshot excluded, >60s age rejected. Add grouped temporal split and normalized target tests; run focused release tests.
2. Implement validated minute candles and complete paired ±0.2%/±1%/±2% snapshots; no invented fine-grained orderbook or cancellation data. Prior as-of mapping; retain timestamps/ages/hash provenance. Windows require full ten minute candles, prewindow volatility history, and eligible depth at both phases. Exclude terminal ties from binary models; report separately. Reject malformed files/duplicates/conflicts, record missing archives and row losses.
3. Create path-only, path+liquidity, path+liquidity interactions designs. Train-only normalization via existing logistic; fixed L2=0.1, no test tuning. UTC chronological day grouping 60/20/20 with one-day embargo at both boundaries; both phases share window split. Predict terminal UP and reversal of observed prefix direction separately; evaluate phase/target separately on identical rows. Output loss/AUC/Brier and descriptive future excursions. Inspect model coefficients, not trader intent claims.
4. Compile only new research binary; execute 108-day public archive acquisition and analysis. Durable new outputs; no unbounded unpacking. Save manifest, dataset, models and report; record gaps and reconstruction tier. Missing days never labelled zero.
5. Focused tests, fmt, workspace check; verify runtime binary unchanged. Report actual held-out improvement or lack thereof and distinguish historical temporal holdout from prospective Future OOS.

## Additional reporting fixed before inspecting results

Primary comparison: phase180 reversal held-out LogLoss, liquidity versus pure K. Other phase/target/design comparisons exploratory, not selectable primary winners. Paired UTC-day block bootstrap (2000 draws, fixed deterministic seed) for loss/Brier deltas; intervals are unadjusted and do not control multi-day dependence. Conditional response/depth profiles use train-only depth tertiles and are descriptive, not matched causal comparisons. Store `comparisons.json` alongside source manifest, row mappings, frozen research models, predictions and metrics.
