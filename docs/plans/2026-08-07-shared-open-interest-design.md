# Shared Open Interest Design

## Problem

The strategy runtime and Crowd Entry currently poll Binance open interest independently. Crowd Entry uses a single three-second request and changes its visible availability state after every individual result. Intermittent upstream latency therefore produces repeated degraded/recovered messages, duplicates outbound traffic, and gives different pipelines different views of OI.

## Decision

The liquidity service on port 8787 becomes the only live OI owner. It uses the existing configured timeout and retry-delay policy, retains the last successful point across refresh failures, and publishes OI together with every liquidity snapshot.

The published OI state contains the value, exchange observation time, age, freshness, and latest refresh error. OI remains an optional research feature: it does not participate in order-book execution-grade or liquidity readiness decisions.

Crowd Entry and the main strategy ingest the shared snapshot state. Each consumer may keep a small local history to calculate change, but neither consumer performs its own Binance OI request while linked to the liquidity service.

## Availability semantics

- One failed refresh does not erase the last good point.
- Freshness is derived from the point age and `oi.stale_after_secs`, not from the latest request result alone.
- A refresh error is observable in the snapshot and health payload.
- Consumers degrade only when OI is genuinely missing or stale, and recover only after a fresh newer point arrives.
- OI failure never blocks the base order book, settlement, or Crowd Entry probability output.

## Compatibility

The new snapshot field is optional on deserialization so older recorded events remain readable. Producers always emit the field. Existing probability thresholds, execution-grade gates, and model governance remain unchanged.
