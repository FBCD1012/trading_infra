# Wall V2 dry-run defect: quiet aggregate-trade stream

Date: 2026-08-27. Branch: `codex/liquidity-wall-v2`.
Starting commit: `e6ee9b8`.

## Observed defect

The first isolated dry-run on `127.0.0.1:8797` had continuous depth, fresh
bookTicker and healthy persistence, but Wall V2 remained unavailable after the
30-second warmup. The health snapshot showed `agg_trade_age_ms=3817` while the
configured source freshness limit was 1,000 ms.

The implementation incorrectly treated time since the last actual trade as time
since aggregate-trade stream failure. Binance does not emit an aggregate-trade
message when no trade occurs, so a quiet interval is valid negative evidence,
not proof that the websocket is disconnected.

## Fix

- Preserve `agg_trade_age_ms` as an observable diagnostic.
- Evaluate aggregate-trade source availability against the configured websocket
  idle timeout, which is the point at which the existing stream supervisor
  reconnects the socket.
- Continue requiring depth and bookTicker data ages to satisfy the strict Wall
  V2 source-freshness threshold.
- Continue using the 250 ms provisional attribution window and recent trade IDs
  for cancellation-versus-execution attribution.
- A stream beyond its websocket idle timeout remains unavailable; the fix does
  not convert a disconnected feed into a healthy feed.

## Verification

- Red state: the new frame field was absent from the live driver and compilation
  failed, proving the runtime path had not yet implemented the distinction.
- Added tests prove a healthy stream with a 3,817 ms-old last trade can complete
  warmup, while an unhealthy stream remains `Unavailable`.
- `cargo test -p trading-runtime --all-targets`: 693 core tests, 5 Wall V2
  terminal tests and 2 deterministic replay tests passed.
- The rebuilt release dry-run reached `wall_engine_warmed_up=true` with continuous
  depth, fresh bookTicker, zero pending attributions, active persistence and more
  than 40 GiB available.

No probability, threshold, model artifact or trading authorization changed.
