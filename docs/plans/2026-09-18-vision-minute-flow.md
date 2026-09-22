# Minute flow enrichment implementation plan

**Goal:** Extract already downloaded 1m quote flow/count and compare pure K, K+flow, K+flow+range liquidity and fixed interactions, offline Rust only.

**Architecture:** Opt-in `--with-flow` in existing research binary; preserve old default mappings/models and immutable outputs. Add serde-defaulted/omitted optional row fields for readable flow evidence. No live/model/cache mutation, new downloads, dependencies, commits or promotion.

**Steps:**
1. Failing test for exact taker buy/sell reconstruction and rejection of taker quote > total quote; failing flow feature test with future prefix excluded.
2. Parse minute quote_volume/count/taker_buy_quote_volume, validate nonnegative finite flows, expose raw last/prior-minute evidence and ten bounded/log-normalized features. Avoid dividing by near-zero net pressure.
3. Fixed designs 7/17/26/34 features: current OHLC, ten flow features, nine existing range depth, four prior and four flow interactions. Existing L2=.1/train-only preprocessing/date boundaries/labels unchanged. Compare against pure K and flow-only baseline on identical windows.
4. Run offline cache to new `_03_flow` output. Keep prior `_01/_02` immutable. Reused test segment is exploratory, not new pristine OOS. Day intervals unadjusted.
5. Focused new tests plus old frozen audit, research library, fmt/workspace check; preserve runtime binary SHA. Save protocol/features/evidence/metrics and actual supported findings.
