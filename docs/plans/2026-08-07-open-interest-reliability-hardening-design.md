# Open Interest Reliability Hardening Design

## Problem

The shared OI architecture is present on the Crowd Entry feature branch, but the running liquidity service can still be an older binary whose payload does not contain OI. Backward-compatible deserialization turns that producer/consumer mismatch into an ordinary missing value, so operators cannot distinguish a deployment problem from a Binance outage.

The shared refresher also uses a two-second outer timeout and short 200/800 ms retries. Live probes showed that a reused Binance connection normally completes below 150 ms, while a cold TLS path can exceed three seconds or time out. A single request result therefore remains too influential, and the current diagnostics do not identify transport, HTTP, decode, or stale-data failures.

## Considered approaches

### Restore one OI poller per consumer

This would hide old liquidity producers, but duplicates Binance traffic and allows each strategy process to observe different OI state. It recreates the original flapping problem and is rejected.

### Use five-minute OI statistics as the live fallback

The historical endpoint is useful for seeding and reconciliation, but its minimum five-minute period cannot represent current OI freshness. Treating it as live would weaken as-of integrity and is rejected.

### Harden the shared liquidity-owned feed

The liquidity service remains the only live OI owner. Producers publish an explicit OI contract version and a three-state availability record. Consumers remain operational when OI is absent, but report an incompatible producer separately from an upstream outage. This is the selected approach.

## Data contract

`OpenInterestSnapshotV1` remains backward-readable and gains operational metadata:

- contract version
- availability: `healthy`, `degraded_usable`, or `unavailable`
- last attempt and last successful request times
- exchange observation time and age
- last request latency and attempt count
- consecutive failure count
- classified error kind and error detail

Availability is derived as follows:

- `healthy`: a fresh last-good point exists and the latest refresh succeeded
- `degraded_usable`: a fresh last-good point exists but the latest refresh failed
- `unavailable`: no point has ever been observed or the last-good point is stale

A successful request carrying the same exchange timestamp proves request health but does not create a new strategy observation.

## Runtime behavior

The OI refresher remains a background, single-in-flight task. It retains the last-good value across failures and never affects base order-book readiness. The initial operating defaults are an eight-second request timeout, a sixty-second normal refresh, and retry delays of 1/2/5 seconds. These values are operational safeguards, not research conclusions; recorded latency distributions will support later tuning.

The health endpoint publishes the OI contract version and operational metadata. Crowd Entry checks the contract version at startup. Version zero means an old producer: it emits one explicit compatibility warning but continues without OI because OI is an optional research feature.

The obsolete Crowd Entry-local OI poll interval is removed from active configuration semantics so operators do not assume a second poller exists.

## Error handling and telemetry

Refresh failures are classified into stable categories such as timeout, connect/TLS/request, HTTP rate limit, HTTP ban, HTTP upstream, decode, and invalid value. The latest detail remains available for diagnosis without erasing the last-good point.

The design does not change probability thresholds, model inputs beyond restoring correctly timestamped OI observations, order-book execution grade, or settlement behavior.

## Testing

Focused tests cover:

- all three availability states
- failure retention and recovery only after a successful request
- same-timestamp responses not creating duplicate strategy observations
- old health payloads decoding as contract version zero
- explicit compatibility diagnosis without blocking startup
- timeout and error classification metadata
- snapshot and health serialization compatibility

Full verification uses formatting checks, focused OI/liquidity/Crowd Entry tests, the complete test suite, and a release build.
