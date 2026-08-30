# Ten-minute Joint Live Recovery Design

## Problem

The standalone joint shadow currently polls canonical M2/M3 and raw Path Risk V2 state files without owning or supervising either producer. When both producers stop, the joint runtime continues admitting one current window every ten minutes. Those windows contain no pricing or path observations, are marked `StaleInput` plus missing/awaiting reasons, and inflate the displayed window count even though they are not samples.

The observed production state confirms both upstreams were stale: the configured M2/M3 state stopped on 2026-08-24 and the raw Path Risk state stopped on 2026-08-30 at 16:18. The joint runtime nevertheless persisted 19 invalid windows. The V1 joint protocol also deliberately contains no fitted probability, so a numeric joint probability must not be invented during operational recovery.

## Approved Behavior

### Admission

Before admitting or updating the current window, the joint runtime validates both upstream state headers against the configured freshness limit. If either state is stale, malformed, or causally behind the current window, it returns an explicit no-progress health result and does not create a joint event. Repeated polling of unchanged stale input must not change state, reports, counters, or files.

Fresh inputs may still produce `Awaiting` during the legitimate M2/M3 phase schedule. Missing observations after their causal deadline remain auditable unavailable evidence, but stale global state is never counted as a sampled window.

When producers recover, collection begins with the first causally eligible current or future ten-minute window. Missed windows are not backfilled.

### Supervision

Add a minimal joint-live coordinator that starts or reuses only the dependencies required by this research shadow:

1. Liquidity feature producer.
2. M2/M3 live shadow producer.
3. Raw Path Risk V2 Future OOS producer.
4. Joint shadow consumer.

The coordinator validates prebuilt binaries, configuration, canonical runtime paths, process ownership, listener health, state freshness, and producer liveness. It stops only children it owns. A reused producer is never killed. Repeated health failure triggers bounded recovery; inability to recover stops the dependent joint process instead of empty-polling.

The coordinator does not start App strategies, Crowd Entry, Polymarket collectors, settlement execution, or formal trading.

### Existing Invalid History

The existing 19 invalid events remain immutable evidence. Reports distinguish admitted complete/partial windows from legacy stale-invalid windows, and quality/sample counters exclude stale-invalid events. No historical state file is deleted or rewritten merely to improve metrics.

### Probability

V1 remains an interpretation shadow and does not emit a numeric adjusted probability. A real joint probability requires complete same-window M2, M3, Path M2, and Path M3 observations, event-blocked training, protected Future OOS, and calibration validation. Operational recovery must not introduce heuristic probability arithmetic.

## Interface

- Preserve `scripts/start_ten_minute_joint_shadow.sh` as the consumer-only launcher.
- Add a separate minimal supervised joint-live launcher with explicit config, bind, runtime root, producer binary, artifact, input, output, freshness, and retry options.
- Extend terminal status with per-source age and a no-progress reason.
- Preserve all existing JSON/CSV schema fields and output paths.

## Testing

- Stale upstream state does not admit a window or mutate persisted state.
- Repeated stale polls are idempotent.
- Fresh pre-phase input admits an awaiting lifecycle window.
- Recovery begins at the first causally eligible window without backfill.
- Historical stale-invalid events remain loadable but are excluded from sample-quality counts.
- The supervised launcher starts/reuses only the four approved components.
- Owned children stop on Ctrl-C; reused producers survive.
- Producer death and stale-state failure are surfaced and bounded.
- No command enables formal trading or settlement execution.
