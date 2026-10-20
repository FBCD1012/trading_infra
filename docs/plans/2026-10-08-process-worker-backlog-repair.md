# Process Worker Backlog Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep short process-evidence writer stalls from killing the continuous collector, preserve order and evidence, and distinguish failed exits from still-running shutdowns.

**Architecture:** Replace the eight-command admission limit with an explicitly budgeted FIFO (8192 wall points unchanged, plus 256 frames, 16 MiB estimated retained allocation and 1024 commands). Count in-flight work against the budget as well. No blocking disk work on inference, no loss/coalescing of frames, no altered watermarks or quality policy. Exhaustion and genuine storage/worker errors still fail closed. Remove redundant large evidence clones and trace individual background stages and backlog. Ordered shutdown barriers bypass data admission limits but share the existing shutdown deadline.

**Tech Stack:** Rust standard channels and RAII budget reservations, existing sealed atomic JSON storage/Trace, Bash 3.2-compatible launcher, isolated Python launcher fixtures.

## Scope

User approved repair after the observed PROCESS_WORKER_QUEUE_UNAVAILABLE failure. Preserve dirty/untracked dependencies in current codex/wall-evidence-continuity checkout; no model/algorithm change, sample deletion/rewrite, live start/stop, promotion, merge or push. Existing process evidence protocol and hashes remain compatible. Earlier plans and verification remain intact.

## Task 1 — Reproduce, then repair bounded ordered backlog

- Add a paused-worker regression that submits more than eight batches and compares the final durable frames/evidence against synchronous ProcessStore execution. Run and observe old-code queue-full failure.
- Add budget/in-flight/disconnect/shutdown and failure-propagation tests; do not turn true overload into a successful sample.
- Implement allocation-aware bounded reservations held until processing finishes; preserve every batch and watermark.
- Publish backlog/high-water/slow-task diagnostics, including separate ingest/pair and serialization/hash/write stage wall times. Do not call wall time CPU or fsync time.
- Remove the evidence and pair row clone before save, retaining exact seals and immutable writes.

## Task 2 — Truthful shutdown reporting

- Extend isolated launcher tests for child exit 7/9, already reaped children, delayed normal shutdown and actual timeout.
- Report stopped-with-errors separately from timeout/unconfirmed shutdown; preserve original nonzero exit, data and locks, and do not falsely declare safe data flush.

## Task 3 — Verify and hand off

- Run worker/store/boundary/continuous/progress Rust tests and launcher/PTY tests. Run bash syntax and formatting checks.
- Replay existing large process evidence read-only into isolated temporary output. Compare resulting frames and hashes; capture timings and backlog.
- Run workspace all-target check and workspace tests; disclose unrelated pre-existing architecture failures if still present.
- Request independent code review, resolve substantive issues, rebuild affected release binaries, record verification in artifacts/verification/process_backlog_20261008/REPORT.txt.
- No live collection restart. Provide the existing one-command launcher after verified build.

## Outcome

Scoped backlog/commit/diagnostic/launcher changes implemented and independently
reviewed. Focused red-to-green tests and read-only large-payload replay pass.
No model or existing sample mutation. Workspace tests still report the two known
unrelated architecture failures; no merge/push. See
`artifacts/verification/process_backlog_20261008/REPORT.txt` for counts, boundaries,
and release hashes.
