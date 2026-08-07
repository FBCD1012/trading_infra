# Shared Open Interest Implementation Plan

1. Add a backward-compatible OI snapshot contract and tests for fresh, stale, missing, and failed-refresh states.
2. Extract the existing retry/timeout fetch policy from the strategy application into a shared market-data module.
3. Add a non-blocking OI refresh task to the liquidity engine, retaining the last good value and publishing health metadata.
4. Remove Crowd Entry's direct Binance poller and update its local OI history from liquidity snapshots.
5. When the main strategy is liquidity-linked, update its OI buffer from liquidity events and disable its duplicate live poller. Preserve standalone polling when no liquidity link is configured.
6. Verify targeted behavior, all targets, release compilation, and clean shutdown.
