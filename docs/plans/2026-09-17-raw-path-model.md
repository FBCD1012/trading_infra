# RAW Path Model Implementation Plan

**Goal:** Build and train a research-only remaining-excursion candidate from RAW windows.

**Architecture:** Offline Rust research module and binary, no runtime dependencies or promotion. Freeze source bytes, retain collector identities, recompute phase labels, split by independent window chronologically with one-window embargo at boundaries. Separate M2/M3 heads; no direction probability or joint fusion.

**Tech Stack:** Existing Rust quantile boosting, serde JSON, Infra CSV/storage/observability. No new dependencies.

## Approved scope

At 120/180 seconds, extract causal prefix-only price and one-second flow summaries. Predict remaining maximum up/down relative to phase price, with P50/P80/P95. Compare constant training quantiles with regularized shallow quantile boosting selected on validation only. Project nonnegative noncrossing quantiles and report projected pinball/coverage. Test holdout is untouched by fitting/selection. No post-hoc calibration in this first candidate.

## Tasks

1. Add failing tests for causal extraction, remaining labels, chronological groups and quantile ordering.
2. Implement source snapshot, quality recheck, extraction, split and deterministic quantile boosting; immutable run output.
3. Run tests; build dataset and train; report test metrics by phase/side/collector tier, baseline comparisons and research blockers.

## Limits

Event-time reconstruction, not receive-time verified live features. Legacy collector semantics unproven. Small holdout and rejected-window selection bias. Incompatible with old PathRiskV2 feature protocol and joint layer. Changes limited to offline scripts/docs; preserve existing dirty work and running collectors.
