# Runtime Stability Improvements Design

**Goal:** Prevent long-running settlement persistence and warmup behavior from blocking the live market-data loop while keeping research/model behavior unchanged.

**Scope:** Settlement retention/indexing/non-blocking health, volume-profile readiness, Binance historical seed retry and liquidation observability, configuration semantic validation, and daily/risk report scheduling/failure persistence. Poly/Fair/Fusion model training and thresholds are explicitly out of scope until enough data exists.

## Design

- Settlement keeps completed historical evidence only for a configurable retention window. Cleanup runs from the existing background maintenance boundary, deletes only acknowledged terminal rows, and reports failures without blocking the live loop. A partial index makes startup health counts selective.
- Volume profiles expose readiness only after a minimum fraction of their requested horizon is covered. Alpha consumes only profiles that satisfy the requested window's coverage, preventing short warmup data from being counted as multiple independent confirmations.
- Binance seed loading remains asynchronous. A bounded exponential retry loop continues after transient or terminal REST failures, while live websocket feeds remain available. Liquidation feed age is exposed separately from the core execution-grade gate.
- Config loading parses YAML and then validates semantic invariants before any service binds. Validation rejects impossible durations/limits, unsafe empty paths, and duplicate Alpha stage ownership.
- Daily/risk report generation is connected to the existing scheduled research/report boundary. Each failed report writes a compact failure record so operators can distinguish missing data from code/storage errors.

## Safety

No exchange order path, Alpha rule thresholds, Poly/Fair/Fusion model files, or existing user changes in the Liquidity files are modified. Cleanup is conservative: only acknowledged terminal records older than the configured retention period are eligible.

## Verification

Each behavior gets a focused regression test first, followed by `cargo fmt --check`, focused tests, and `cargo test --all-targets`.
