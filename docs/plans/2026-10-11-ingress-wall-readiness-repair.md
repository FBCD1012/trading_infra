# Ingress and Wall Readiness Conservative Repair

> Execute with superpowers:executing-plans and test-driven-development; preserve all existing dirty work.

**Goal:** Expose the source of socket read delays and report wall recovery state accurately without loosening gates or restarting live collection.

**Architecture:** Infra owns monotonic socket progress/backpressure measurements. Core owns an optional, backward-readable wall readiness diagnostic. Runtime publishes the real readiness/reset state; research carries that evidence into process exclusions. Existing admission booleans, clocks, thresholds, RAW identities and model features remain unchanged.

**Tech Stack:** Rust, Tokio, serde, existing Trace.

## Approved scope

User approved the conservative option on 2026-10-11: receive-blocking diagnostics, specific wall failure/warmup reasons, and confirmed recovery-state corrections. No automatic reconnect, proxy mutation, live restart, sample deletion, or threshold relaxation. The existing 1s live-depth-gap reset remains fail-closed; make it visible, not silently remove it.

Current working branch `codex/wall-evidence-continuity` contains necessary uncommitted/untracked prerequisites unavailable in the older attached worktrees. Reuse this branch without resetting, copying, committing unrelated changes, or creating a separate data generation. Do not replace running release binaries. Low-priority single-job test builds only; no simultaneous benchmark/live acceptance test.

## Task 1 — Socket evidence

Files: `crates/trading-infra/src/websocket_transport/heartbeat.rs`, its `tests.rs`, and `crates/trading-runtime/src/liquidity_feed_observability.rs`.

1. Write a paused-time test that fills a durable queue and requires periodic read-progress evidence while backpressured. Watch it fail because no diagnostic is emitted.
2. Add bounded, once-per-second measurements: connection ID, timer scheduling lateness, frame counts/ages, queue use/high water, backpressure duration. Use monotonic clocks; do not parse or alter payloads.
3. Emit through the existing transport observer/Trace. Preserve control priority, backpressure, heartbeat deadlines and stop/drain behavior.
4. Run heartbeat unit tests, including fairness and stop/drain tests.

## Task 2 — Wall readiness evidence

Files: core `liquidity_wall_v2.rs`; runtime `liquidity_wall_v2/{engine,freshness}.rs`; snapshot fixtures; research `wall_process_collection/source_diagnostics.rs`.

1. Add red tests using serialized snapshots: a stale BBO must be diagnosed as stale BBO, not new warmup; a live depth receipt gap must expose its reset reason while preserving the 30s gate.
2. Add optional readiness diagnostics, including actual freshness limit and last warmup-reset reason. Keep old snapshots readable and all existing predicates unchanged.
3. Correct cache-aging diagnostics so later stale facts cannot retain a misleading ready explanation. Keep a fail-closed fallback for old producers.
4. Propagate detailed reasons into research process source diagnostics; never turn missing diagnostics into eligibility.
5. Test initial warmup, short stale recovery, hard stale, receipt gap, sequence gap, clock regression, cached aging and old schema compatibility.

## Task 3 — Verification and handoff

Run focused infra/runtime/core/research tests, `cargo check --workspace --all-targets`, relevant architecture checks, then broader tests as resources permit. Use `CARGO_BUILD_JOBS=1`, low priority, and no live binary promotion. Inspect diff against pre-existing changes. Report source changes separately from live efficacy: seconds-long ingress latency remains unproven fixed until a later instrumented run identifies its cause.

## Investigation checkpoint — user redirected to deeper root-cause analysis

The user explicitly requested deeper evidence before continuing changes. Task 2 is not implemented. Two proposed serialized readiness-contract tests were observed RED (missing fields), then withdrawn from the source while that schema design is on hold; existing behavioral tests are untouched. No recovery rule, model, threshold, or production binary has changed in this step.

Completed two 120-second isolated Rust comparisons (receive-only versus the existing journaled path), plus a simultaneous independent Node WebSocket comparison. All used public streams via the configured local HTTP proxy; temporary tapes were separate from production. No compilation ran during these comparisons. Results reproduce seconds-long exchange-to-receipt delays even without disk persistence or wall calculations, with no receive-queue backpressure and only millisecond-scale scheduler lateness. Therefore synchronous checkpoint writes are a confirmed blocking operation but not established as the cause of these seconds-long delays. New connections are not uniformly faster than old ones, so an age-based reconnect is not justified by current evidence.

Read-progress instrumentation was used in those isolated probes; it is not yet active in the running collector. The investigation also identifies the existing >1s receipt-gap -> 30s warmup reset and all-or-nothing process-window admission as loss amplifiers. Their behavior remains unchanged pending a specific integrity-preserving recovery design.

Verification at this checkpoint: heartbeat 20/20, runtime feed-observability 13/13, wall-engine 30/30; changed-file rustfmt check passes. Production binary hashes and PIDs 30578/31163 are unchanged. Full workspace tests were not run for this diagnostic-only step. Evidence is saved in `artifacts/verification/ingress_wall_diagnosis_20261011/summary.json` with the two probe rounds, source-window diagnostics, thread sample, archive hashes, and an audited 2.422s quiet trade interval with contiguous aggregate/raw trade IDs. Process collection currently rejects trade age over 2s despite the engine's explicit healthy-quiet support; this predicate mismatch needs a separate causal-input repair, not blind age-limit relaxation.
