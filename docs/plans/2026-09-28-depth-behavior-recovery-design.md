# Depth Behavior Attribution Recovery Design

## Problem

The depth-delta attribution path can enter a self-propagating rejection state. A primary coverage failure advances `invalid_through_ms`; the next interval that crosses that boundary is rejected through the same helper, which advances the boundary again. Consecutive depth intervals can therefore keep moving the boundary forward even after trade coverage recovers.

The comparison also mixes clock domains: `invalid_through_ms` is an exchange-time boundary, while the enqueue guard currently compares it with the local receive-time `since` field. Top-level liquidity health reports transport and order-book readiness but does not report the availability of the derived cancellation/refill feature.

## Selected Design

Use a correctness-first, feature-scoped recovery contract:

1. Compare gap boundaries only with `execution_since_ms`, the exchange-time start of the depth interval.
2. Split primary invalidation from secondary rejection. Transport/coverage loss and dropped work advance the gap boundary; an interval that merely overlaps an existing gap is rejected without extending that gap.
3. Recover automatically when a completely covered interval starts at or after the fixed boundary. Never infer behavior for an interval that overlaps a gap.
4. Publish a versioned depth-behavior health snapshot with readiness, pending count, accepted/rejected counters, consecutive rejection count, last rejection reason, and the current valid boundary.
5. Keep general order-book `execution_grade` unchanged. Consumers that require cancellation/refill behavior must use the feature-specific health/readiness contract and continue to treat the feature as unavailable while degraded.

## Data Flow

The ordered analysis worker remains the single owner of attribution state. It publishes a combined `DepthBehaviorPublicationV1` over the existing watch channel: the optional behavior snapshot plus its health snapshot. The driver copies both fields into the engine state, and the existing V1 liquidity snapshot and health response expose the feature-specific health without changing Wall V2 topology semantics.

## Compatibility

- Existing JSON readers remain compatible through additive fields with serde defaults.
- Existing market feeds, Raw Tape, Wall algorithms, OOS admission, and global execution-grade logic are unchanged.
- Missing behavior remains `None`; the new health field explains why it is missing and prevents absence from being interpreted as a zero-valued observation.

## Verification

- A regression test reproduces one primary gap followed by multiple adjacent intervals and proves the boundary does not move on secondary rejections.
- Clock-domain tests prove local receive time cannot make an exchange-time interval appear valid.
- Recovery tests prove the first fully covered post-boundary interval becomes publishable.
- Contract tests cover serialization defaults and HTTP health exposure.
- Focused runtime/core tests run before workspace checks.
