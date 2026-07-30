# Settlement Hot Path Design

## Problem

Realtime liquidity updates call the settlement kernel from the market runtime loop. The
kernel currently loads every armed task for every aggregate trade, deserializes every
payload, and opens a separate SQLite transaction for every task. Hundreds of
microstructure tasks therefore starve market-stream consumption and make otherwise
live data appear minutes old.

## Approved design

Preserve the existing settlement contract: trades remain ordered by exchange event
time and aggregate-trade id, extrema include eligible pre-boundary trades, the first
post-boundary trade resolves the task, late evidence remains invalid, and trace and
idempotency behavior remain unchanged.

Move the work inside SQLite's set-oriented path:

1. Use the monotonic Binance aggregate-trade id as an in-process watermark so
   overlapping two-second liquidity snapshots only submit new trades.
2. Open one transaction for the complete ordered batch.
3. Update extrema for eligible `track_extrema` tasks with one set-based statement.
4. Select and deserialize only armed tasks whose boundary is due for each trade.
5. Resolve all selected tasks inside the same transaction.

The dominant microstructure lane does not track extrema, so future microstructure
tasks become an indexed lookup instead of hundreds of row decodes and transactions.
On restart the watermark intentionally resets, allowing the current snapshot window
to replay against the persistent idempotent store. A separate asynchronous settlement
worker is deferred unless profiling after this change still shows meaningful
runtime-loop contention.

## Verification

- A regression test proves future armed tasks are not deserialized during a due trade.
- Existing ordering, extrema, late, duplicate, and trace tests must remain green.
- Focused settlement tests, formatting, and the complete Rust test suite must pass.
