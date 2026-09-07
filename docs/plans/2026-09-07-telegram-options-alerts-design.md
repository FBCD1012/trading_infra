# Telegram BTC Options Alerts Design

## Goal

Extend the Deribit BTC options research collector with non-blocking Telegram group notifications. Confirmed large option trades are delivered immediately, while one structure summary is delivered at each Beijing-time ten-minute boundary. The feature remains research-only and never starts or authorizes trading.

## Operator contract

The existing `scripts/start_btc_options_research.sh` remains the only launcher. Telegram delivery is enabled only when both `TELEGRAM_BOT_TOKEN` and `TELEGRAM_CHAT_ID` are present. Secrets are read from the environment, never persisted or printed. Missing Telegram configuration leaves Deribit collection fully operational and reports that notifications are disabled.

## Architecture

Large-trade classification and portrait construction remain owned by `trading-research`. The collector emits typed notification intents into a bounded Tokio channel. A dedicated Telegram sender task owns HTTP delivery, retry timing, and a durable outbox. The market-data loop never waits for Telegram network I/O.

The Telegram HTTP client belongs to `trading-infra`, because it is an external transport. Message selection, formatting, deduplication keys, ten-minute boundary scheduling, and delivery policy belong to `trading-research`. No dependency is added to `trading-runtime` or the root trading CLI.

## Large-trade alerts

Both Deribit official Block Trades and empirically classified large trades are eligible. A message contains Beijing observation time, source class, contract, Call/Put, aggressor direction, expiry, strike, amount, premium notional, causal index price, and Delta notional when available.

The stable identity is `venue + trade_id`. A trade received again through reconnect overlap or REST recovery is not enqueued twice. Recovery rows older than the current live session watermark are persisted but do not create user notifications, preventing restart floods.

## Ten-minute summaries

Summary scheduling is aligned to Beijing clock boundaries at minute `00/10/20/30/40/50`. Each closed boundary is sent at most once. The message contains BTC spot, maximum OI and Gamma-OI concentration strikes, Put/Call OI and volume ratios, 25-delta skew, the deterministic structure conclusion, and the completed ten-minute large-trade totals split by source and direction.

Missing or stale facts are displayed as unavailable. They are never converted into zero and never produce a fabricated bullish or bearish conclusion.

## Reliability and backpressure

The producer uses a bounded in-memory queue and a durable JSONL outbox. A large-trade intent that cannot enter the queue is durably appended for later delivery. Summary backpressure keeps only the newest unsent summary because stale periodic summaries are not useful.

The sender uses bounded exponential backoff. Telegram HTTP 429 responses honor `retry_after`; transient transport and server errors retry without stopping Deribit collection. Permanent request errors are recorded with a sanitized reason. Successful delivery marks the outbox record delivered using an atomic state update.

## Message safety

Telegram messages use plain text rather than Markdown or HTML, so contract names and diagnostics cannot break formatting. Bot tokens are redacted from all error messages and URLs. Message length is capped below Telegram's limit.

## Testing

Pure tests cover boundary scheduling, deduplication, live-versus-recovery eligibility, large-trade formatting, summary formatting, and queue overflow policy. Transport tests use a local HTTP server to verify request shape, retries, 429 handling, and secret redaction. Launcher tests verify opt-in environment behavior and confirm no unrelated services start.

