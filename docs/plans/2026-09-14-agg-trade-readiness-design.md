# AggTrade Readiness and Quiet-Market Display Design

## Goal

Prevent legitimate empty REST recovery responses and quiet-market intervals from being treated as aggTrade failures, while keeping real disconnects and ID gaps blocking execution-grade data and suppressing repeated terminal noise.

## Design

The REST parser will represent an empty `aggTrades` response as a successful empty result. The driver will record that the exchange was queried successfully, but it will not fabricate a trade or advance the trade event timestamp. Execution-grade checks will continue to require fresh depth and book-ticker events, while aggTrade liveness will use the existing 30-second WebSocket idle boundary for quiet periods and the recovery cursor for missing IDs. Actual HTTP errors, timeouts, and unresolved ID gaps remain blocking.

The Path collector will debounce its unavailable message: emit one transition when entering a degraded state and one transition when data becomes usable again. Repeated identical failures remain silent; settlement and active-window status continue to print.

## Validation

Add tests for empty aggTrade parsing, successful empty recovery, unresolved gap behavior, and repeated identical collector errors. Run focused runtime/infra/research tests, format checks, release builds, and one live window after restart.
