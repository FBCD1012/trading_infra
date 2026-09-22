# Liquidity Full Task Timing Implementation Plan

**Goal:** Capture complete ordered task duration, four delta attribution phases,
aligned wall/CPU measurements, and in-flight task age without changing market
facts, model logic, causality, queue admission, or freshness gates.

**Architecture:** Add an Infra interval measurement contract and a bounded
atomic Runtime worker diagnostic state. Preserve existing depth_analysis and
queue fields; add explicit task-body completion and in-flight identity/age.
Four delta phases are row_build, behavior_windows, recorder_enqueue and
behavior_publish. Missing CPU or skipped phases serialize as null, not zero.

**Tech Stack:** Rust Instant, existing per-thread CPU clock, atomics, tracing,
existing observability_event.v1 JSONL writer and Tokio watch tests.

## Approved design and limits

The user approved adding full-task timing + four phase timings + same-interval
CPU + current task age after the 476ms investigation. This is instrumentation,
not a performance fix. Do not replace existing observer semantics; log distinct
worker task-body timing (including tick/complete_delta) after the closure returns.
Queue waits are separate. Worker reset/admission and shutdown finalization are
not scientific task-body measurements. CPU cannot be read from the driver for
another thread: only wall-clock age is available while a task runs.

Use generated per-worker numeric task IDs and fixed task-kind names. No new
unbounded symbol/event registry, global lock, collector, service or notification.
Retain last and maximum task measurements so later quick tasks do not erase the
only evidence of a slow task. Slow >=100ms events are WARN with unique task or
operation identity to avoid DEBUG sampling and identical-error aggregation.
Writer congestion can still drop events and must remain counted; do not block.

## Task 1 — Worker visibility regression

- Modify/test: crates/trading-runtime/src/liquidity_analysis_worker.rs.
- Write an existing-API test holding a real worker closure on a channel.
- Capture metrics while held, release/drain before asserting: active ID, age,
  explicit last completed duration and CPU, inactive after completion.
- Run `cargo test -p trading-runtime in_flight_task -- --nocapture` and observe
  missing diagnostic fields before production changes.
- Implement bounded atomic diagnostics in a dedicated Runtime file if needed.
  Reader snapshots must not wait on scientific threads; inconsistent snapshots
  must be marked unavailable, never silently combined into invented data.
- Cover panic clearing, max retention and task-kind propagation.

## Task 2 — Aligned interval and slow-event contract

- Modify/test: crates/trading-infra/src/observability/compute.rs.
- Add interval wall_us/thread_cpu_us with unavailable CPU preserved as Option.
- Test sleep versus CPU, supported/unsupported clocks and same-thread scope.
- Add measured completion helper retaining compute.completed protocol and
  emitting compute.slow with complete quality and operation identity >=100ms.
- Test multiple slow events in a real writer with DEBUG disabled; no observer
  sampling/aggregation suppression, and no new required business schema fields.

## Task 3 — Delta phases and actual call sites

- Modify/test: liquidity_depth_analysis_delta.rs,
  liquidity_depth_analysis_tests.rs, liquidity_driver.rs.
- Time row_build, behavior_windows, recorder_enqueue, behavior_publish and total
  using the same interval API. Generation-obsolete publication timings are null.
- Controlled behavior watch read-lock test must show >=100ms publish duration
  without falsely charging row_build; release before assertions/shutdown.
- Mark production jobs depth, trade, recovered_trades and tick without changing
  admission flags or closure bodies. Existing periodic queue state carries age.

## Task 4 — Verification and handoff

- Run focused Red/Green tests, Infra observability tests, Runtime all-lib tests,
  architecture boundaries, isolated offline release pressure tests, workspace
  formatting/check and feasible workspace tests.
- Document new fields, boundary caveats, slow event retrieval and exact tests.
- Do not claim the historical 476ms cause is proven or fixed by instrumentation.
- Do not start live collectors, rebuild running services, commit, merge or push
  without explicit authorization. Preserve the existing dirty worktree.

## Execution record

Tasks 1–4 implemented. Red tests confirmed missing active age, missing four
phase data, disabled DEBUG leakage, and timing a recorder enqueue that never
happened; targeted regressions now pass. CPU null and separate worker instance
identities are covered by the real JSONL writer integration.

Final verification: Runtime 793 passed / 7 opt-in ignored; Infra observability
16 unit + 15 protocol + 1 timing integration passed; Runtime writer integration
4 passed; architecture 168 passed; isolation script 3 passed. Workspace
all-target check, formatting and diff whitespace checks passed. Full workspace
test suite and online soak not run.

Release offline pressure: first full run 6/7 (sustained research writer failure,
precise cause unproven); isolated writer rerun passed; second full run 7/7.
Keep this failure in the handoff rather than claiming flawless stability.
See docs/operations/liquidity-task-timing-2026-09-17.md for boundaries and results.
No live collector/service actions, Git mutations or historical-root-cause claim.
