# BTC Options Large-Trade Collection Design

## Goal

Extend the isolated BTC options research collector so it records and reports large executed trades without producing a trading signal.

## Definitions

The collector keeps two independent facts:

1. `OfficialBlock`: a row returned by Binance Options `/eapi/v1/blockTrades`.
2. `EmpiricalLargeTrade`: an ordinary public trade whose absolute premium notional passes both a configurable absolute floor and the rolling Q99 of comparable trades.

Comparable trades share option type, expiry, and empirical absolute log-moneyness band. The rolling reference uses only trades observed before the candidate trade. Until the bucket has the configured minimum history, the empirical classification is `Unresolved`; the raw trade is still persisted.

Counts describe exchange prints, not unique traders. Order-book size is not included because resting orders are not executions.

## Architecture

- `trading-infra` owns Binance REST/WebSocket transport and lossless wire parsing.
- `trading-research::btc_options` owns versioned trade facts, deterministic classification, rolling ten-minute aggregation, rendering, and persistence.
- `btc_options_research` composes the existing quote/OI loop with one BTC options trade stream and periodic block-trade polling. It owns bounded reconnect and shutdown; it starts no unrelated service.

The raw persisted row preserves exchange IDs, exchange/event/receive clocks, symbol, price, signed quantity, premium notional, exchange direction, source, and classification evidence. REST recovery and the live stream can expose the same official block, so dedupe keys are the exchange-wide `(symbol, trade_id)` and do not include transport source. The low-frequency 24-hour ticker and Greeks portrait refreshes every 30 seconds by default while the trade WebSocket remains continuous.

## Classification and direction

The empirical rule is:

```text
large = premium_notional >= absolute_floor
        AND premium_notional >= prior_bucket_Q99
        AND prior_bucket_samples >= minimum_samples
```

All thresholds are CLI-configurable and included in the recorder identity. Directional summaries use the exchange side plus the latest causal option delta; missing side or delta stays unresolved and never becomes zero. The display separates call/put buy/sell counts, premium notional, and signed delta notional.

## Storage and display

- Raw trades: hourly gzip JSONL partitions under `raw/trades/`.
- Ten-minute summaries: append-only `large_trade_windows.v1.jsonl`.
- Recorder state: adds raw, block, empirical-large, and summary row counters.
- Terminal: one in-place portrait line with `10m官方Block`, `10m普通大单`, premium, directional counts, and delta notional. No BUY/SELL instruction and no probability is emitted.

Low disk pauses these new research writes under the existing guard but does not stop in-memory collection or the quote/OI portrait.

## Failure handling

- WebSocket closure or idle timeout reconnects with bounded exponential backoff.
- A quiet trade stream is not considered dead before Binance's documented ping cadence; the idle timeout is five minutes.
- HTTP 429/418 responses are never retried in a burst. They pause all options REST polling for the exchange-provided interval, or for a conservative default, while WebSocket trades continue to be recorded.
- REST block polling retries through the existing client policy.
- Duplicate REST pages and WebSocket reconnect replay do not increase counts.
- Unknown contracts, future exchange timestamps, malformed IDs, or non-finite values are rejected or explicitly unresolved.
- Temporary missing delta affects only delta notional, not factual trade counts.

## Verification

Tests cover wire parsing, dedupe, causal Q99 classification, sparse-history unresolved status, official block counting, ten-minute boundary assignment, call/put side aggregation, missing-delta neutrality, persistence round trips, low-disk behavior, reconnect composition, and research-only display. Focused crate tests, formatting, workspace checks, and launcher tests must pass.
