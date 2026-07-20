# Polymarket Adaptive REST Fallback Design

## Goal

Keep the public Polymarket market WebSocket as the primary real-time source while
using REST midpoint requests as a selective recovery path. Reduce timeout blast
radius, prevent REST data from replacing fresher WebSocket quotes, and preserve
fresh 5m/15m probability context for the 600-second research strategy.

## Selected Approach

Use a hybrid of an adaptive priority queue and WebSocket-first fallback.

### Priority tiers

- Tier 0: active 5m and 15m directional contracts. Check every second and place
  them first in any REST recovery cycle.
- Tier 1: next-period 5m/15m contracts and near-term contracts relevant to the
  600-second horizon. Check every three seconds.
- Tier 2: longer-horizon target-price contracts. Check every five to ten seconds.

REST eligibility is determined from the latest accepted quote. An asset is
eligible when no quote exists, its WebSocket quote is stale for its tier, or a
contract rotation needs an initial snapshot. A fresh WebSocket quote suppresses
the REST request for that asset.

## Adaptive Batching

- Start with eight assets per REST batch and no more than two concurrent batches.
- Track rolling request latency and consecutive failures.
- Reduce a batch to four assets when latency or failures cross the degraded
  threshold.
- Restore the batch size gradually after consecutive healthy requests.
- Retry only the failed batch with bounded exponential backoff and jitter.
- Never retry an expired asset or an asset that has since received a fresh
  WebSocket quote.

The scheduler must remain below the configured Polymarket public rate limits.
Batch size and cadence remain configurable; adaptive state is runtime-only.

## Quote Precedence

Each quote carries source and receive time. Acceptance uses this order:

1. A newer WebSocket quote always wins.
2. A REST midpoint may fill a missing or stale quote.
3. A REST response captured before the current quote cannot overwrite it.
4. A REST midpoint does not manufacture bid, ask, spread, or depth fields.

The latest snapshot continues to expose `websocket`, `rest_midpoint`, or stale
state so downstream research can distinguish primary data from fallback data.

## Error Handling And Observability

REST failures are isolated per batch. A failed low-priority batch cannot delay an
active 5m/15m recovery request. SLO observations include request count, batch
size, latency, failed asset count, retry count, scheduler mode, and quote source.
The aggregated warning includes the dominant failure class without logging a
warning for every request.

WebSocket reconnect behavior remains unchanged. The REST scheduler must not
weaken the existing 2-second research quote-age gate.

## Configuration

Add conservative settings under `polymarket` for initial/minimum/maximum batch
size, maximum concurrency, tier cadences, stale thresholds, degraded latency,
healthy recovery count, and retry backoff. Existing `rest_midpoint_interval_ms`
remains accepted as the Tier 0 default for backward compatibility.

## Tests

- Active 5m/15m assets are scheduled before later and long-horizon assets.
- Fresh WebSocket quotes suppress REST requests.
- REST responses cannot overwrite a newer WebSocket quote.
- One failed batch does not discard successful batches.
- High latency or repeated failure shrinks the batch size.
- Healthy requests restore batch size gradually.
- Retry backoff is bounded and expired/fresh assets are removed before retry.
- Existing midpoint parsing, snapshots, contract rotation, and research age gates
  remain compatible.

## Non-Goals

- No change to live Alpha or XPA decision thresholds.
- No authenticated Polymarket trading or user-channel integration.
- No weakening of stale-data or execution-grade gates.
