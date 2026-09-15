# Path Structure Compact Live Status Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:test-driven-development to implement this plan task-by-task.

**Goal:** Prevent the RAW V2 one-line countdown from wrapping and leaving stale terminal rows.

**Architecture:** Keep authoritative recorder state unchanged. Replace only the verbose heartbeat projection with a deterministic compact renderer and preserve durable event lines.

**Tech Stack:** Rust, Cargo tests.

---

### Task 1: Lock the compact output contract

**Files:**
- Modify: `tests/ten_minute_path_structure_raw_v2_cli.rs`

1. Require the compact `[路径]` heartbeat.
2. Reject the verbose `真实轨迹采集中` heartbeat.
3. Run the focused test and confirm failure.

### Task 2: Implement and verify

**Files:**
- Modify: `crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs`

1. Render compact active and waiting heartbeat strings.
2. Add exact unit tests for both strings.
3. Run focused CLI and binary tests.
4. Run formatting, release build, and diff checks.
