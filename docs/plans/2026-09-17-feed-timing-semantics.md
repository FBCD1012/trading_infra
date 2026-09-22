# Feed timing semantics implementation plan

**Goal:** Remove snapshot-age masquerading as per-message processing latency.

**Architecture:** Add optional `timing_v2` metadata to each FeedLatencySnapshot, separating event/receive age from measured processing. Old JSON without this metadata remains readable and its legacy total field remains interpretable only as age. New snapshots expose true engine/total timings only when a matching message was measured at consumption; absent or mismatched measurements are null. Execution and service readiness use explicit ages, preserving existing thresholds. Snapshot clock remains separate from message completion.

**Tech stack:** Rust, serde additive metadata, chrono clock boundaries, monotonic Instant for processing duration.

User explicitly authorized fixing the old timing semantics following the blocking fix. Do not start/stop collectors, change models/CSV facts, relax freshness, commit or push.

## Tasks

1. RED: extend actual timestamp replay to require unknown processing latency null instead of 1992ms. Verify failure.
2. Core: optional `FeedTimingMetricsV2`; processing-completion timestamp optional; compatibility age accessors for old snapshots; update core gates to ages.
3. Runtime: build ages separately, attach measurements captured once by driver for depth/aggTrade/bookTicker, keyed by sequence ID and receive stamp. Clear/mismatch measurements on replacement/REST/recovery. Processing uses Instant; queue wait uses captured local wall-clock boundaries and rejects negative intervals. Do not label R-E as pure network delay.
4. CLI/trace: explicit age/queue/processing/receive-to-complete labels, v2 metadata exported via HTTP; emit summary per snapshot through existing ComputeObserver without business-payload duplication.
5. Tests: quiet-time age advances but measured latency constant; unknown/null, wrong identity, causal clock validation, old JSON compatibility and stale-age still blocked despite low measured latency; all three driver branches wired.
6. Verify focused, core/runtime suites, architecture, relevant integration, workspace all-target check, fmt/diff. Build release runtime; do not automatically launch.

## Measurement boundaries / compatibility

- E = exchange event timestamp; R = local decoded-message receive timestamp; D/F = driver ingestion start/completion; S = snapshot timestamp.
- `timing_v2.event_age_ms = S-E`, `received_age_ms = S-R`, queue = D-R, processing = monotonic ingestion elapsed microseconds. Engine latency = queue + processing (millisecond resolution); total = R-E + engine latency. Cross-clock estimates are not pure network delay.
- Ingestion completion excludes subsequent engine snapshot computation/export; those stages retain their separate ComputeObserver timings. R is not a NIC timestamp and does not include pre-decode receipt instrumentation.
- Deprecated `engine_processed_at` stays a non-null snapshot-assembly clock for existing readers. True nullable per-message completion is `timing_v2.processing_completed_at`.
- Historical CSV/model/readiness-diagnostic names containing `latency` retain their existing age inputs through explicit accessors. No model artifacts, features, training protocols or freshness thresholds are silently changed.
- New HTTP/feed JSON and CLI/trace separate ages from measured latencies. Unmeasured/mismatched/invalid clocks produce null rather than invented zero. Existing running processes require an operator restart to load the new binary.

## Verification (2026-09-17)

- Original aggTrade replay first failed RED (`engine_latency_ms=1992` instead of unmeasured/null), then passed with age explicitly separate.
- Runtime library: 750 passed, including quiet-time invariance, identity mismatch, start/completion clock regression, old JSON/unknown-version compatibility, sub-millisecond future timestamps, and stale aggTrade with fresh depth/bookTicker remaining rejected despite low true measured latency.
- Core library: 68 passed; Alpha integration: 43 passed; market structure integration: 10 passed.
- Architecture boundaries: 168 passed; Path Risk V2 feature-tape integration: 9 passed.
- Independent read-only review found no blocking timing/gate issues; two legacy script display omissions were corrected and tested, including compatibility with the host Ruby version.
- Display tests: 2 passed (Ruby helper assertions and Python service-panel cases); both affected scripts pass syntax checks.
- Workspace all-target check passed. No collectors/services were launched or stopped; model artifacts and freshness thresholds were not changed.
- Formatting and diff whitespace checks passed; release `trading_system` binary rebuilt successfully. Focused measurement tests also passed after final edits.
