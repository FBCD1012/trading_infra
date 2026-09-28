# Liquidity nonblocking research implementation plan

**Goal:** Remove research persistence and depth REST waiting from the live Liquidity select loop without weakening freshness or research quality.

**Architecture:** A dedicated ordered, bounded worker owns the existing Path Risk V2 recorder (including feature/settlement CSV and durable JSON). Producers use try_send only. Overflow disables the research worker and rejects its pending settlements; it never backpressures market ingestion. Depth resync runs in a separate task with at most one request in flight; only its result is applied by the driver. Existing recorder schemas/math and execution freshness predicates remain unchanged.

**Tech stack:** Rust std threads/sync_channel/atomics, Tokio tasks and mpsc.

User approved isolating blocking requests and synchronous writes after the local diagnostic replay. Implement locally, without commits, live shutdown/start or promotion. Actual feed metrics remain legacy age-based fields; correcting their public contract is separate from this blocking fix.

## Task 1 — Regression gates

- Add architecture regression checks to `tests/architecture_boundaries.rs`: the driver must not await depth REST or call synchronous research persistence.
- Run the focused tests before production changes; they must fail against the current driver.
- Add deterministic worker tests with a blocked consumer: producer returns while consumer is blocked, overflow disables rather than blocks, shutdown drains accepted commands, failure rejects pending research.

## Task 2 — Isolate research work

- Create `crates/trading-runtime/src/path_risk_v2_worker.rs`; register in runtime lib.
- Start the recorder off the async thread; preserve one ordered owner, reuse its existing algorithms and ledgers.
- Commands: trade, tick (captured runtime timestamp, optional phase input), shutdown via channel closure.
- Snapshot large phase inputs only when due; preserve caller timestamps despite disk backlog.
- Full queue is fail-closed. Reject pending labels before stopping; surface warnings and atomic health counters. Never silently continue after losing a trade.
- Drain and checkpoint on graceful shutdown using spawn_blocking join.

## Task 3 — Isolate depth resync

- Add result channel and in-flight flag in `liquidity_driver.rs`.
- Spawn bounded REST work; continue processing feeds while awaiting result.
- Keep book absent/unready during resync. Buffer at most 1024 deltas while snapshot is in flight, replay the snapshot bridge and subsequent deltas with existing sequence checks. Overflow or a gap rejects the replacement book and requires another resync.
- Apply success/failure on main loop, preserve existing retry/backoff; abort owned pending request on shutdown.
- Test responsiveness and single-flight/error handling with deterministic tasks, no exchange requests.

## Task 4 — Verify

- Focused worker and architecture tests, existing Path Risk V2 feature/settlement tests, runtime library suite.
- cargo fmt --all -- --check; git diff --check; cargo check --workspace --all-targets.
- Build release runtime only after source verification. Report tests actually executed and that running services have not been replaced.

## Verified results

- RED: both driver architecture tests failed on synchronous persistence / direct depth await. The stalled-writer producer test also failed with blocking send, and passed after replacing it with try_send.
- Runtime library: 744 tests passed (local listener tests run with native permissions).
- Architecture boundaries: 167 tests passed. Existing Path Risk V2 feature/settlement integration: 9 passed.
- Real worker test compares feature CSV, settlement CSV and durable state byte-for-byte to the synchronous recorder; accepted inputs/labels are unchanged.
- Overflow test persists pending settlements as rejected and verifies restart cannot later settle them as accepted.
- Depth tests cover bounded timeout, owned-request cancellation, single flight, ingestion during a stalled request, buffered snapshot bridge, gap/overflow rejection and replay-before-live ordering.
- Independent review caught loss of depth business-pipeline processing during recovery; fixed by replay through the original branch and explicitly resetting Wall/tape evidence. Follow-up review found no remaining blocking issue.
- Workspace all-target check, formatting and diff whitespace checks passed. No services started/stopped, data reset, commit, merge or push performed.

## Diagnostics scope

`path-risk-v2-research-writer` emits lifecycle/error events, throttled DEBUG `research.worker.progress` (queue depth, processed/dropped, last completed command queue wait and processing microseconds) and a drain/failure summary. Measurements use monotonic Instant, not last market-event age. Queue overflow disables this research recorder until a manual restart; market ingestion continues. An irrecoverable disk failure is observable but cannot guarantee final durable rejection writes succeeded.

Legacy public `engine_latency_ms` / `total_latency_ms` fields remain age-based in this patch; do not interpret them as actual per-message queue or processing delay. Correcting their public contract for all feeds is a separate change. No trading freshness thresholds or model inputs were relaxed.
