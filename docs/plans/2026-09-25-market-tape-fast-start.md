# Market Tape Fast Startup Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Eliminate archive-size-dependent Market Tape startup while preserving active-tail integrity and backward compatibility.

**Architecture:** Persist verified segment tail metadata in the existing manifest and recover closed-stream state from manifests instead of replaying every archived frame. Legacy manifests receive structural validation at startup and full checksum validation when replayed; active tape remains fully scanned and checksum-verified.

**Tech Stack:** Rust, Tokio, serde, gzip, SHA-256, Cargo integration tests.

---

### Task 1: Lock the cold-start regression with a failing test

- Add a regression that corrupts an already-consumed old gzip segment.
- Confirm the old implementation fails by revalidating that segment.

### Task 2: Persist and recover verified tail metadata

- Add optional backward-compatible manifest tail fields.
- Recover closed-stream state from lightweight manifests.
- Fully scan raw-only pending segments; defer compressed legacy content validation until replay.

### Task 3: Skip consumed archives in the reader

- Filter closed segments by the persisted consumer checkpoint.
- Restore the last delivered generation so gap boundaries remain correct.

### Task 4: Verify

- Run Market Tape and trading-infra tests.
- Run workspace formatting and checks.
- Measure readiness against the existing production-sized archive without rewriting it.
