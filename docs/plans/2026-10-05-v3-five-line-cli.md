# V3 Five-Line CLI Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace repeated default V3 cards with five fixed rows: prediction, reason, last settlement, OOS evaluation, and current status.

**Architecture:** A pure presentation module projects existing frozen predictions, candidate routes, settlements, reports and progress. The CLI owns a small terminal renderer and caches the existing report between events. No inference, identity, gate, data, producer or launcher ownership changes; verbose output retains existing evidence. Keep this continuation on the existing V3 branch because it depends on its uncommitted integration; do not merge, commit, restart or clean user data.

**Tech Stack:** Rust, existing serde JSON records, ANSI cursor positioning, existing launcher and Trace.

---

## Approved design

The user selected the proposed fixed compact panel and requested one additional reason row. The reason is the saved inference route and probability comparison, not a claim of causality or a fabricated wall narrative. Depth/flow rejection and zero learned weight remain distinguishable. Research-only status stays visible; settlement retains T0+10m semantics. Non-TTY output must not contain ANSI; detailed evidence remains available through `--verbose` and existing persisted records.

## Task 1: Pure projection and terminal renderer

Files: create `crates/trading-research/src/fixed_joint_oos_panel.rs`, export it in `src/lib.rs`, minimally expose the existing candidate pairing predicate.

1. Write failing unit tests for exactly five labelled rows, saved DOWN probability, dynamic reason versus fallback, missing/unpaired candidates, authoritative settlement and sample counts, missing metrics, and unchanged JSON inputs.
2. Write failing terminal tests for five physical rows, cursor-up redraw, control-character sanitization, wrap restoration and idempotent finish.
3. Implement the smallest display-only projection and renderer. Read, never re-fit/re-score/re-admit. A spinner advances only with observed trade progress, not elapsed wall time.
4. Run `cargo test -p trading-research --lib fixed_joint_oos_panel` and existing display tests.

## Task 2: CLI wiring

File: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`.

1. Default compact mode updates the same five rows in a TTY; `--verbose` retains existing cards. Non-TTY prints compact snapshots at meaningful transitions, not each polling tick.
2. Reuse the existing report-writing schedule and show unavailable metrics honestly. Do not change the frozen model or `JointOos::build_sha` inputs.
3. Ensure error/interrupt exit restores terminal state and emits one ending newline through a drop guard. Do not restart a running collector.
4. Test parsing, build the collector, exercise a temporary no-market PTY session with Ctrl-C, and verify no prediction/settlement or identity changes.

## Task 3: Verification

Run focused renderer/tests, research library regression, workspace all-target check, release collector build, frozen-artifact `--validate-only`, and `git diff --check`. Record any pre-existing workspace failures separately. Preserve the current model file hash and OOS build identity. No Git integration without a user request.

## Implementation and evidence (2026-10-05)

- Added the five-row pure projection, trade-driven spinner and terminal renderer. The reason distinguishes saved enhancement, zero learned weight, unavailable range input and missing candidate. It is not a causal explanation of market prices.
- Default TTY redraws in place; non-TTY contains no cursor escapes; `--verbose` preserves detailed evidence. Scope-exit restoration covers errors as well as normal Ctrl-C.
- Review found asynchronous Trace terminal mirrors could move the panel cursor. The direct-invocation PTY test reproduced this without the launcher's environment override. Compact mode now suppresses only the terminal mirror through the shared initializer; the same test verifies durable `module.registered` Trace remains present. Other callers retain their old defaults.
- Passing checks: panel projection/renderer 6 tests, collector binary 3 tests, Infra observability 17 tests, workspace all-target check, release build, frozen bundle validation, and the actual PTY redraw/Ctrl-C test against a local 503 fixture. After the terminal-mirror correction, the full research library passed 336/336 and metrics integration passed 6/6 again.
- Frozen model SHA-256 remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`; OOS inference build SHA remains `116f20877b1f14916f1e838fd391c55fbd32354799ca32693ec9ceb2e15b46ef`. No live collector was started/restarted and no existing samples were changed.
- Full workspace tests were not rerun in this display change. The previously recorded architecture failures (historical binary observability initialization and the repository-wide direct-print budget) remain outside this change; no claim of a fully green workspace suite.
