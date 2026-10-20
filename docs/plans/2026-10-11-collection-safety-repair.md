# Collection Safety Repair Implementation Plan

> Execute task-by-task with systematic debugging, TDD and verification-before-completion.

**Goal:** Fail before starting/replacing producers when disk reserve is insufficient, eliminate missed shutdown notifications, and preserve the exact source-readiness rejection evidence.

**Architecture:** Shell performs filesystem preflight before ownership takeover. Infra retains the existing durable drain and 30-second deadline, registers notifications before reading state and reports the failing feed/stage. Research adds optional diagnostic fields without changing eligibility, frozen features or historical files.

**Tech Stack:** Rust/Tokio/serde, macOS Bash 3.2, Python launcher fixtures.

## Approved scope

User selected the conservative repair on 2026-10-11. No data deletion, live restart, model change, gate relaxation, archive policy change or polling increase. Current free disk is approximately 43 GiB; previous low-disk exit remains valid historical evidence. The actual cause of the old 30-second failure cannot be inferred from its generic error alone.

Work remains on the existing feature branch because uncommitted/untracked collection dependencies are absent from old attached worktrees. No unrelated edits or commits.

## Task 1 — Disk preflight

- Files: `scripts/lib/collection_disk_preflight.py`, fixed-joint and multichain launchers, launcher tests.
- RED: impossible reserve must fail before producer launch or existing-owner replacement; missing nested output uses its existing ancestor, permissions/I/O fail closed, equal-to-reserve is accepted.
- GREEN: shared read-only statvfs probe; print available/required bytes and target. Preserve 15 GiB default; pass the same reserve to the collector.
- Verify: focused Python tests, Bash syntax, full affected launcher tests.

## Task 2 — Shutdown wait race and diagnostics

- File: `crates/trading-infra/src/market_tape.rs`.
- RED: force the final consumer acknowledgement between a failed drain check and waiting; guard must finish promptly. True missing acknowledgement must still fail with feed, cursors and stage.
- GREEN: create notification future before state reads in shutdown/fatal-writer loops; retain durability/checkpoint requirements and timeout. Preserve accumulated failures when a later join times out; classify writer acknowledgement/join/archive join separately.
- Verify: infra market-tape unit/integration tests, including final fsync failure and restart replay. Do not claim compression is the cause of the historical failure.

## Task 3 — Source-readiness evidence

- Files: `wall_process_collection.rs`, its diagnostics module and process tests.
- RED: individually stale/missing/negative depth, trade and book ages, not warmed, sequence gap, simultaneous adaptive-depth failure; serialized diagnostic must distinguish each while retaining original rejection.
- GREEN: optional backwards-readable source evidence with raw ages, flags and adaptive validation error. Per-window sampled-frame reason counts and first bad frame go into evidence, report and compact progress summary. Counters are sampled frames, not independent events. Old missing diagnostics stay explicitly missing.
- Verify: process projection/chunks/reopen tests; no change to old feature results/eligibility.

## Final validation

- Run focused tests, affected architecture checks, workspace fmt/check/test as feasible; distinguish known baseline failures.
- Inspect patch for accidental changes and verify no live processes or user data touched.
- Report code/test status separately from deployment; do not restart the live collector.

## Execution result

All three scoped tasks implemented. Red-to-green regressions verified; 147 distinct focused tests passed. Workspace fmt/check and release build passed. Collector validation against the existing output directory passed. Independent review findings (diagnostic misassociation, CLI truncation, timeout-fixture cleanup) were addressed and re-reviewed.

Architecture tests: 166 passed, 2 pre-existing failures (historical dynamic executable observability and console-write baseline). Full workspace test suite was not run; no merge/push performed.

Evidence: `artifacts/verification/collection_safety_20261011/verification.json`.

No user data deleted, no live collector started/restarted, no quality/model/archive-policy changes. Final available space approximately 34.2 GiB after build/test caches. The old generic shutdown error cannot establish which phase timed out; real feed-delay diagnosis remains subject to the next instrumented run.
