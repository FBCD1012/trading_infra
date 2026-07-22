# Polymarket Connection Resilience Design

## Goal

Keep probability collection continuous across transient Clash/TUN, TLS, Gamma, and WebSocket connection failures without hiding sustained outages or protocol errors.

## Gamma Discovery

- Build one `reqwest::Client` for the collector lifetime and clone its pooled handle into the discovery worker.
- Retry transient connect, timeout, body transport, HTTP 429, and HTTP 5xx failures up to three total attempts.
- Use short bounded backoff between retries.
- Emit per-request warnings only after all attempts fail; successful retry remains debug-only.

## Asset Continuity

Every refresh retains last-known assets whose contract clock is still active when the new discovery result omits them. This applies to directional 5m/15m contracts as well as target contracts. Expired assets are not retained.

## WebSocket Noise And Health

- Continue reconnecting with the existing bounded exponential backoff.
- Classify timeout and handshake EOF as recoverable transport failures.
- A recoverable disconnect before any event is debug-only for the first two consecutive attempts.
- The third and later consecutive attempt is a warning.
- Any received market event resets the consecutive startup-failure counter.
- Non-recoverable protocol/parse errors warn immediately.
- Every disconnect still records an SLO observation.

## Scope

No Clash configuration, Alpha, Paper, Live, probability calculation, contract parsing, or data schema changes.

## Verification

Tests cover retry classification, active directional preservation, expired-asset removal, timeout recovery, and warning escalation. Existing Polymarket and full-project tests must remain green.
