# Live Entry Wall CLI Design

## Goal

Expose a prospective, durable `actual entry + 10 minutes` research result in the existing collection CLI within seconds of settlement. Reuse the existing journaled Binance `aggTrade` source and the existing same-wall V2 evidence. Do not open a second market-data connection, change trading logic, or present the old fixed-window probability as a calibrated entry-plus-ten-minute prediction.

## Evidence Contract

Every strict live pair must be backed by a committed Raw Tape frame. The committed provenance travels with each aggregate trade from infrastructure to the research process:

- feed and symbol;
- connection generation and ingress sequence;
- local receive time and durable commit time;
- payload SHA-256 and source.

The field is optional for backward-compatible decoding. Strict live pairing fails closed when provenance is absent. Direct or legacy non-journaled trades may remain usable by existing consumers but cannot become an exact live pair.

## Prospective Pairing

For each complete ten-minute window:

1. decision time is `window_start + 181 seconds`;
2. entry is the first committed aggregate trade at or after the decision time, within two seconds;
3. target is the first committed aggregate trade at or after `entry_event_time + 600 seconds`, within two seconds;
4. aggregate-trade IDs and committed-frame identities must be strictly ordered and internally consistent;
5. a transport gap, generation transition, provenance gap, restart during a hold, or missing same-wall V2 evidence rejects the affected candidate instead of synthesizing continuity.

Only the short pre-entry buffer and active ten-minute holds are retained in memory. Completed records are sealed immutably under a versioned output directory. A compact report is rewritten atomically for the CLI.

## Runtime Integration

The existing journaled liquidity runtime remains the sole Binance source. The collector observes `recent_agg_trades` from the existing HTTP fact snapshot on every polling cycle. Because the HTTP snapshot is bounded, any aggregate-ID or committed-sequence discontinuity rejects the active candidate; it is never silently bridged.

The existing `ContinuousCollection` owns the prospective collector alongside the dynamic-trade, continuous-radius, and same-wall process collectors. Context registration starts a candidate; subsequent committed trades advance it; settlement and sealed wall evidence finalize it.

On startup, any previously pending hold is marked unusable with an explicit restart reason. Sealed completed records are never modified. New prospective windows continue normally.

## CLI Contract

The compact collection panel adds one stable line:

```text
入场后10m 已结算44｜待结算1｜拒绝10｜同墙合格54｜最新 84923.00→84923.30 上涨
```

The line is refreshed in place with the rest of the CLI. It does not print a scrolling narrative. It reports collection/pairing facts only. Until a separately validated model exists for this exact target, it shows no directional probability and no trade instruction.

## Failure and Shutdown Rules

- Missing committed provenance: reject the candidate.
- Transport or tape generation discontinuity: reject affected active candidates.
- Same-wall process evidence not sealed as V2: reject rather than fill with zero.
- Restart during an unresolved ten-minute hold: seal a rejection; do not resume with assumed continuity.
- Persistence failure: stop admitting new pairs and expose the error.
- Shutdown: flush the compact report and sealed records; do not wait for an hourly Raw Tape archive to close.

## Verification

- serde compatibility for old HTTP snapshots without provenance;
- end-to-end provenance propagation from committed tape frame to HTTP snapshot;
- exact entry and target selection, including the two-second bounds;
- gap, generation, missing-provenance, restart, duplicate, and missing-wall rejection tests;
- immutable persistence and atomic report publication;
- collection panel and compact terminal rendering tests;
- focused Rust tests, relevant Python CLI tests, then offline workspace checking.
