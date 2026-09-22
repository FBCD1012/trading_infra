# Liquidity Hot Path Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Fix all seven findings in the hot-path audit without weakening gates or changing model outputs arbitrarily.

**Architecture:** Keep authoritative book updates ordered in the driver. Transfer immutable before/after frames and trades to a single bounded ordered CPU worker; it owns Wall state, delta/behavior computation and Wall persistence. Return timestamped behavior and publish Wall results with current freshness, original identities and fail-closed overflow handling. Preserve per-update wall/cancellation detection, while computing vacuum topology only at the configured topology cadence.

**Tech Stack:** Rust, std thread + bounded channel, Tokio watch/broadcast, existing observability and recorder APIs.

The user approved the previously presented diagnosis and remediation with “修全部”. Work remains in the dirty canonical workspace to preserve the existing uncommitted dependency changes; do not commit, merge, push or replace user processes in this task.

## Task 1 — Correctness regressions (RED → GREEN)

- Modify/test `crates/trading-runtime/src/liquidity_wall_v2/engine.rs`.
- First add failing tests: quiet snapshots age facts and cannot become warmed; terminal historical walls leave hot state after bounded retention; live strict attribution waits for complete trade progress and late trades cannot become cancellation.
- Run `cargo test -p trading-runtime --lib liquidity_wall_v2::engine` and observe expected assertion failures.
- Implement snapshot-time quality, explicit trade progress enforcement, bounded terminal retention, preserving legacy deterministic replay entrypoints.
- Run focused engine and replay tests; preserve quiet-but-connected trade behavior.

## Task 2 — Equivalent CPU reductions

- Modify/test `liquidity_wall_v2/topology.rs`, `engine.rs`, `events.rs`.
- Test equivalence of rank-selection quantiles to full-sort interpolation, per-update candidate lifetimes despite topology cadence, and deterministic lifecycle projection.
- Keep public complete topology builder; use a cadence-aware builder internally to skip vacuum-only work between published topologies, never skip depth changes/candidate tracking.
- Build previous wall ID index once rather than scan for every next wall.
- Reuse each side’s new immutable book vector and compute delta from captured execution interval rather than cloning full rolling buffers.

## Task 3 — Ordered CPU isolation

- Create/test `liquidity_analysis_worker.rs`; modify `lib.rs`, `liquidity_driver.rs` and relevant lifecycle helpers.
- Tests first: blocked compute does not block driver offers; finite queue fails closed; queued inputs preserve order and identity; reset clears generation; shutdown drains; per-frame output agrees with synchronous engine.
- One worker owns Wall engine/recorder, delta recorder and behavior windows; driver supplies old/new book vectors once, bounded execution evidence and explicit trade-progress certification.
- Generation/failure checks forbid old/incomplete outputs becoming usable. No silent drops or infinite queue; overflow invalidates Wall and records counters.
- Worker shutdown joins outside async hot path and drains persistence.

## Task 4 — Complete observability and gate freshness

- Add compute observers for real depth analysis, topology/candidates, delta, lifecycle and publish; include input rows, queue wait, source identity, rejected reasons and counters.
- Age cached v2 snapshots/health at query time without changing their generated_at identity or falsely advancing input clocks.
- Record per-feed queue occupancy/high-water marks and processing backlog; WS receive time remains explicitly decoded-message receipt, not NIC latency.

## Task 5 — Verification

- Add enabled-Wall deep-book + historical-wall + burst-trade bounded pressure test covering actual analysis worker.
- Run focused correctness/worker/stress/architecture tests, `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`, and workspace tests proportionate to risk.
- Build latest release binaries, repeat isolated 300-second live test using shared gateway and existing proxy; stop/reap only owned diagnostic processes.
- Publish measured before/after metrics and remaining limitations. Do not declare a full fix from compilation or synthetic throughput alone.
