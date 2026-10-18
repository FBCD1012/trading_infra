# Continuous Collection Automatic Generation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make continuous collection survive collector/model identity changes automatically without mixing or losing old samples.

**Architecture:** Derive a deterministic generation key inside the collector from its authoritative model/build identity. Launch the collector in an immutable generation directory and publish an atomic display-only registry whose current report remains separate from cumulative historical counters.

**Tech Stack:** Rust/serde/clap, macOS Bash 3.2, Python standard library, existing atomic persistence and launcher fixtures.

---

### Task 1: Authoritative generation key

**Files:**
- Modify: `crates/trading-research/src/fixed_joint_oos.rs`
- Modify: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`
- Test: `crates/trading-research/src/fixed_joint_oos.rs`

1. Write a failing test showing that the key contains the same model/build identity used by `JointOos::open_collection`.
2. Run the focused Rust test and confirm the missing API failure.
3. Add one shared identity constructor and a print-only CLI option that performs no output writes or source startup.
4. Run the focused library and binary tests.

### Task 2: Atomic generation registry and cumulative display

**Files:**
- Create: `scripts/lib/continuous_collection_registry.py`
- Modify: `crates/trading-research/src/collection_progress.rs`
- Test: `scripts/tests/test_continuous_collection_registry.py`
- Test: `crates/trading-research/src/collection_progress.rs`

1. Write failing tests for atomic registry creation, unique reports, bounded paths, cumulative settled counts and current-only liveness/process/pending state.
2. Run them red.
3. Implement the registry helper and read-only registry projection.
4. Run focused tests green.

### Task 3: Launcher integration

**Files:**
- Modify: `scripts/start_multichain_collection_live.sh`
- Modify: `scripts/start_continuous_depth_collection_live.sh`
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/tests/test_multichain_collection_live.py`
- Modify: `scripts/tests/test_fixed_joint_probability_live.py`

1. Add failing fixtures proving an identity change chooses a new deterministic directory, old v3 stays unchanged, readiness uses the current report, the shock CLI receives the registry, and explicit custom paths remain unchanged.
2. Run the fixtures red.
3. Resolve/register the generation before leases or market startup and pass current/registry paths to their distinct consumers.
4. Run launcher lifecycle, syntax and terminal tests green.

### Task 4: Verification

1. Run focused Rust and Python suites.
2. Run `cargo check --offline --workspace --all-targets` and build the two release binaries.
3. Run `git diff --check` and Bash syntax checks.
4. Execute an isolated fixture startup with a copied legacy identity, verify automatic new-generation selection and one Ctrl-C drain.
5. Inspect canonical files read-only; do not start or replace the user's live collection unless explicitly requested.
