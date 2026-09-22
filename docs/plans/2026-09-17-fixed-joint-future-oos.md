# Frozen interaction joint Future OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Run the frozen uncalibrated interactive_path candidate against prospective real market windows, without trading or fitting.

**Architecture:** Shared pure prefix feature extraction lives in core. A research evaluator reads fresh local Liquidity trades, freezes T0 and phase snapshots, stores predictions before separate settlements, binds the full artifact and feature protocol, and rejects late/missing inputs. Existing RAW collectors and legacy OOS files remain untouched.

**Tech Stack:** Rust, existing Infra HTTP/atomic JSON/process locks/observability, supervised Bash launcher.

## Task 1: Pure prefix contract

Files: core/raw_path_features.rs, core/lib.rs, research/raw_path_model.rs.
Write a test comparing 121/181-point prefix-only features to historical phase_row; run `cargo test -p trading-research --lib prefix_only`. It must fail before implementation. Move the existing 20-feature calculation without changing arithmetic; keep label derivation offline. Test invalid/missing grids and future immunity.

## Task 2: Frozen evaluator and lifecycle

Files: research/fixed_joint_oos.rs, research/lib.rs, infra/path_structure_sources.rs.
Write tests for future clocks, restarted windows, changed artifact identity, phase deadlines, missing trade IDs, no future outcome in prediction, and zero-row report. Implement validated embedded frozen bases and raw joint parameters, prospective admission, frozen phase snapshots, receive/compute/decision clocks, atomic durable state and separately idempotent prediction/settlement ledgers. Use T0 live closed-minute volatility with explicit source tier, never a later rolling value. Persist rejection evidence and research-only release status.

## Task 3: Operator entrypoint

Files: research/bin/fixed_joint_probability_oos.rs, scripts/start_fixed_joint_probability_live.sh, scripts/tests/test_fixed_joint_probability_live.sh.
Test argument forwarding, missing binary/artifact failure, upstream readiness/reuse, startup failure, owned child death and signal cleanup. The single command starts/reuses Gateway/Liquidity only, not unrelated strategies or a competing RAW collector. Existing collectors must not be stopped. Trace remains background-only.

## Task 4: Verify and document

Run focused crate tests, launcher tests, `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`, architecture tests. Build the new release binary and validate its help/artifact checks. Document the one-command launch, T0 preheat, M0 provenance difference, rejection clocks and report metrics. Preserve artifacts and all unrelated dirty changes; no commit/push/promotion.
