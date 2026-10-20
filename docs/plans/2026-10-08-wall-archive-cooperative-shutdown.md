# Wall archive cooperative shutdown implementation plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** On graceful shutdown, defer unpublished hourly Wall archives, drain admitted observations to durable staging, and report completion only after all owned coordinators exit.

**Architecture:** An out-of-band, one-way checkpoint request interrupts archive preparation at bounded work boundaries. Publication retains its existing immutable schemas and compression levels. Cancellation preserves and syncs source staging; existing next-run recovery publishes it. The final rename/commit section remains non-interruptible. The outer multichain launcher owns terminal shutdown progress; shared REST services remain alive.

**Tech Stack:** Rust std threads/atomics, gzip/XZ, existing Wall staging and recovery; macOS Bash 3.2; isolated Python launcher tests.

## Scope / execution

- Continue in the existing dirty feature checkout: untracked modules are required dependencies. Preserve all unrelated edits and samples. No live restart, cleanup, model change, commit, merge, or push.
- [x] Add failing cross-hour checkpoint and composed CLI shutdown regressions.
- [x] Add cooperative cancellation through archive encode/compress/hash/verification before publication, including error-safe temporary cleanup and durable deferred-row accounting.
- [x] Drain admitted commands and checkpoint even when hourly publication is deferred; prove restart recovery is exact and idempotent.
- [x] Make only the outer composed CLI announce whole-workflow completion; show elapsed shutdown progress without scrolling. Ignore repeated interrupts during durable shutdown.
- [x] Run focused storage/launcher/terminal tests, formatting/workspace checks, review and proportional builds. Record evidence and limitations in artifacts/verification/archive_shutdown_20261008/REPORT.txt.

## Acceptance

Tests must cover cancellation before/inside compression, verification and prepublication, multiple hour crossings in a draining queue, checkpoint failures, unchanged full publication, exact replay after two restarts, no temporary published archive on cancellation, and no misleading success before the last owned coordinator exits. No hard latency guarantee is possible for a blocked kernel fsync or one library call; report measured test timings separately from the prior natural 24.8s incident.

## Review repairs within shutdown scope

- Defer old-hour checkpoint paths, not just row counts; sync them at final checkpoint. Transient old-hour sync failure must not discard the admitted next-hour row.
- Combine worker join/failed-state and finisher checkpoint result, then propagate through Runtime and HTTP. Missing acknowledgement is an error.
- Preserve unexpected owned-child exit codes, including already exited children. Preserve original launcher startup errors instead of replacing them with generic cleanup failure.
- Existing global architecture failures (historical tool Trace initialization and console-call baseline) remain outside this shutdown change; do not declare the entire workspace test suite green.
