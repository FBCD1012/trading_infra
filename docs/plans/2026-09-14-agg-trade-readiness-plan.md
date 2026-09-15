# AggTrade Readiness and Quiet-Market Display Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Distinguish quiet aggTrade periods from real feed failures and stop repeated degraded-state output.

**Architecture:** Keep exchange response parsing, recovery state, readiness policy, and terminal display separate. Empty REST responses are successful evidence of no new rows; only transport/protocol failures and unresolved ID gaps block recovery.

**Tech Stack:** Rust workspace, Tokio runtime, Axum health API, Bash launcher, Cargo tests.

---

### Task 1: Lock the empty-response contract

**Files:** `crates/trading-infra/src/binance_rest.rs`, `crates/trading-infra/tests/binance_rest_gateway.rs`

Write a failing parser test asserting `[]` returns `Ok(Vec::new())`, then implement the minimal parser change and run the focused test.

### Task 2: Separate successful empty recovery from errors

**Files:** `crates/trading-runtime/src/liquidity_driver.rs`, `crates/trading-runtime/src/liquidity_driver_policy.rs`, runtime tests

Add a failing policy test for a quiet stream inside the 30-second WebSocket idle boundary. Preserve recovery-cursor gap blocking, reset retry backoff after any successful response including empty, and avoid emitting an error for empty results.

### Task 3: Debounce Path collector degradation output

**Files:** `crates/trading-research/src/bin/ten_minute_path_structure_raw_oos.rs`, collector tests

Add a failing test for repeated identical source errors and implement transition-based output so identical errors are printed once.

### Task 4: Verify and operate

Run focused tests, `cargo fmt --all -- --check`, release builds for the liquidity and Path binaries, restart the owned live launcher, and inspect health plus the next settlement.

### Task 5: Commit

Commit only the design/plan and implementation files for this fix; leave unrelated dirty worktree changes untouched.
