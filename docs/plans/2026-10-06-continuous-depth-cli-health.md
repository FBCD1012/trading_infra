# Continuous Depth CLI Health Repair Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Never show an unusable zero-radius or one-sided continuous-depth observation as ready.

**Architecture:** Keep raw evidence validation and training admission unchanged. Strengthen the collector's existing `validate_available` health projection, already shared by its CLI, persisted report and Trace. Translate the two demonstrated unusable-input states in the five-line CLI; retain stable rejection codes in machine-readable health.

**Tech Stack:** Rust Research, existing continuous-depth Core contracts, Rust integration tests.

## Scope and design

User requested repair against the CLI annotation after the read-only diagnosis. Prefer one shared health fix over a renderer-only special case, which would leave report/Trace falsely healthy. Do not change the Core raw-frame validator: a zero-radius observation is valid evidence of missing coverage and must remain recordable. No model, sampling, training gate, upstream REST refresh, late-trade policy, sample cleanup or live-process restart changes.

Continue in the existing dirty feature checkout because the collector and required protocols are uncommitted there. Preserve unrelated changes; no commit or merge is authorized.

## Steps

1. Add regression tests in `crates/trading-research/tests/continuous_depth_collection.rs`: zero radius, missing either side, valid positive radius recovery without rewriting a frozen bad phase, and unchanged stale/missing-input rejection. Assert health, report, five-line rendering and evidence preservation.
2. Run `cargo test -p trading-research --test continuous_depth_collection depth_health -j2 --quiet`; observe the readiness assertions fail before implementation.
3. In `src/adaptive_near_depth.rs`, after strict current observation validation, require positive certified radius and a finite nonempty two-sided accumulation at that radius. Reuse `ContinuousDepthV1::at_radius` and existing projection error codes; no fixed minimum bps.
4. In `src/continuous_depth_collection.rs`, display `深度不可用：可确认半径为0` or `深度不可用：共同范围缺少双侧档位`; retain generic errors otherwise. Rename the age to `快照接收` so it is not presented as exchange latency.
5. Rerun targeted tests, adaptive projection regressions, research library/binary tests, scoped format checks and workspace check. Build the release collector for next manual launch; do not replace the currently running process.

## Acceptance

- A zero-radius or one-sided fresh snapshot is unavailable in CLI, JSON health and the existing Trace health caller.
- Valid positive-radius evidence recovers health; historical rejected phases remain unchanged.
- No positive fixed bps threshold, no missing-value zero fill, and no new polling or REST requests.
- This repairs health reporting only; certificate refresh and the independent late-trade rejection remain unresolved.

## Verification

- Red: the zero-radius and empty-side readiness tests both failed because old health returned `Ok(())`.
- Green: all 3 new `depth_health_*` tests passed, including recovery without retroactive evidence repair and positive sub-0.1 bps input.
- Regression: Research library 341 passed / 4 ignored; CLI 3 passed; adaptive depth 9 passed; available context 6 passed / 1 ignored; collector 12 passed. No failures.
- `cargo check --workspace --all-targets -j2 --quiet`, scoped `rustfmt --check` and `git diff --check`: passed.
- Independent read-only review: no P1/P2 findings; confirmed shared CLI/report/Trace health and unchanged phase admission/projection.
- No live restart, upstream request policy change, model switch, sample rewrite or deletion.
- Release collector built successfully (`cargo build --release -p trading-research --bin fixed_joint_probability_oos -j2`). SHA-256: `4f38c290d8ac457aa463533dfb3e803e2c8970963af75266fae97e07f1ed2c60`. Running processes retain their old executable; next manual launch uses the new one.
