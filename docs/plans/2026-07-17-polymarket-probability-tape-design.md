# Polymarket Probability Tape Design

## Goal

Collect public Polymarket probability order books without credentials and without changing the Binance liquidity or Alpha runtime.

## Architecture

- `exchange/polymarket_ws.rs` owns the public Market Channel protocol, subscription heartbeat, message parsing, and reconnectable session boundary.
- `app/polymarket_probability.rs` converts protocol events into a versioned research tape, maintains best prices, and schedules compressed storage rotation outside the WebSocket read path.
- `polymarket-probability` is a standalone CLI command. `scripts/start_polymarket_probability.sh` provides the one-command research entry point.

Token IDs are explicit configuration. Automatic market discovery is intentionally excluded because a similarly named market can have different resolution semantics.

## Data Contract

The default CSV contains one row per target-price quote change or trade:

- Full `book` messages are reduced to best bid, best ask, midpoint, and spread.
- `price_change` is written only when the best quote changes.
- `best_bid_ask` writes a quote observation.
- `last_trade_price` writes an executed probability.

Full bid/ask probability levels remain available through `record_depth_levels: true`, but are disabled by default to keep storage aligned with target-price probability research.

Every row includes receive/event timestamps, market and token IDs, a configured label, best bid, best ask, mid probability, and spread. Contract prices are stored as decimal probabilities in `[0, 1]`.

## Safety

- Public read-only WebSocket only; no API key or order endpoint.
- The collector is a separate process and cannot alter live Alpha behavior.
- Invalid probability values are rejected.
- PING is sent every 10 seconds, idle connections reconnect with capped exponential backoff.
- Output path, asset IDs, timeouts, and retention are configuration-driven.

## Verification

Protocol fixture tests cover subscription payloads, book arrays, level changes, best quotes, trades, and invalid prices. CLI parsing, configuration defaults, CSV output, and the launch script are covered separately, followed by the full Rust test suite.
