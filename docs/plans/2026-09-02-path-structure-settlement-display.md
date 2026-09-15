# Path Structure Settlement Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Render Path Structure RAW V2 settlements without Rust `Option` and boolean debug syntax.

**Architecture:** Keep persisted settlement facts unchanged and introduce display-only pure helpers in the collector binary. Lock the operator-facing contract with focused tests.

**Tech Stack:** Rust, Cargo tests.

---

### Task 1: Lock the CLI contract

**Files:**
- Modify: `tests/ten_minute_path_structure_raw_v2_cli.rs`

1. Add assertions requiring `最终方向` and forbidding the old `上行={:?}` formatter.
2. Run the focused test and verify that it fails for the old output.

### Task 2: Implement human-readable settlement formatting

**Files:**
- Modify: `crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs`

1. Add pure helpers for direction, optional BPS, and yes/no values.
2. Replace the debug-format `println!` with the operator format.
3. Add focused helper tests for UP, DOWN, FLAT, unavailable BPS, and trainability.
4. Run focused tests, formatting checks, and the affected package check.
