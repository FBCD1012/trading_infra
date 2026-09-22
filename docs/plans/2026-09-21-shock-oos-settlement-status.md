# Shock OOS Settlement Status Semantics Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Separate genuinely pending settlements from permanently unavailable settlements and distinguish session from cumulative rejection statistics.

**Architecture:** Load the append-only V3 rejection ledger into a typed projection at startup, deduplicate rejection events by `(event_id, reason)`, and restore attempted identities so restarts cannot append the same rejection again. Derive CLI settlement status from observation, settlement, and unique rejection identities; keep the raw row count in the report for audit.

**Tech Stack:** Rust, serde JSONL, existing compact terminal renderer and atomic JSON report.

---

### Task 1: Correct CLI settlement status

1. Write a failing renderer test requiring separate `待结算` and `不可用结算` values.
2. Add explicit pending and unavailable counts to `ProgressSnapshot`.
3. Derive both counts from authoritative persisted identities, not subtraction alone.
4. Run CLI renderer tests.

### Task 2: Restore and deduplicate rejection state

1. Write a failing test with repeated legacy settlement-deadline rows.
2. Add a typed rejection record and unique `(event_id, reason)` projection.
3. Restore attempted observation and settlement identities at startup.
4. Preserve old rows without rewriting them and prevent future duplicate appends.

### Task 3: Clarify report statistics

1. Write a failing summary test for session counts, cumulative unique counts, and raw cumulative rows.
2. Add `session_rejections`, `cumulative_rejections`, and `cumulative_rejection_rows` to `report.json`.
3. Add pending and unavailable settlement counts to the report.
4. Run research tests, format, release build, and validation-only protocol check.
