# Polymarket Connection Resilience Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Absorb transient Gamma and WebSocket connection failures while preserving active contracts and surfacing sustained outages.

**Architecture:** Reuse one pooled Gamma client, wrap Gamma requests with bounded transient retry, retain active last-known assets during partial refreshes, and gate WebSocket warnings by consecutive recoverable startup failures. Existing SLO recording remains unchanged.

**Tech Stack:** Rust, Tokio, Reqwest, Tokio Tungstenite, Cargo tests.

---

### Task 1: Active Contract Continuity

**Files:**
- Modify: `src/app/polymarket_probability/discovery.rs`
- Modify: `src/app/polymarket_probability/tests.rs`

1. Add failing tests proving an active directional asset is retained and an expired directional asset is removed.
2. Generalize the existing target-only preservation helper to all active contracts.
3. Run focused preservation tests.

### Task 2: Pooled Gamma Client And Retry

**Files:**
- Modify: `src/app/polymarket_probability.rs`
- Modify: `src/app/polymarket_probability/discovery.rs`
- Modify: `src/app/polymarket_probability/tests.rs`

1. Add failing tests for transient Gamma failure classification and retry delay.
2. Add a shared Gamma client builder and pass the client through startup and worker discovery.
3. Retry transient request failures up to three attempts with bounded backoff.
4. Run all Polymarket probability tests.

### Task 3: WebSocket Warning Escalation

**Files:**
- Modify: `src/app/polymarket_probability.rs`
- Modify: `src/app/polymarket_probability/tests.rs`

1. Add failing tests for timeout recovery and warning escalation on the third consecutive recoverable startup failure.
2. Track consecutive pre-event failures and reset after receiving data.
3. Keep SLO recording on every disconnect and immediate warning for non-recoverable errors.
4. Run focused tests.

### Task 4: Verification

1. Run `cargo fmt --check` and `git diff --check`.
2. Run Polymarket tests and the full `cargo test` suite.
3. Commit the implementation without restarting the active collector.
