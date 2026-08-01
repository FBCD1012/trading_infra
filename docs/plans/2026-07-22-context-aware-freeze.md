# Context-Aware Microstructure Freeze Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Bind frozen microstructure candidates to market session and volatility regime without mixing old validation state.

**Architecture:** Extend the configuration and canonical candidate signature with two existing v3 contexts. Build exact context signatures during edge aggregation, then start a v3 freeze state and a version-2 configured candidate while leaving Paper and Live behavior unchanged.

**Tech Stack:** Rust, serde YAML/JSON, Cargo integration tests, existing microstructure edge and freeze modules.

---

### Task 1: Specify context-aware signatures

**Files:**
- Modify: `tests/microstructure_freeze.rs`
- Modify: `src/config/tests.rs`

1. Change the coarse-context test to require separate Asia/Medium and Europe/High metrics.
2. Add hash tests for session and volatility changes.
3. Add config assertions for candidate version, context, and v3 state paths.
4. Run the focused tests and confirm they fail because the fields do not exist.

### Task 2: Implement exact context grouping

**Files:**
- Modify: `src/config/research.rs`
- Modify: `src/research/microstructure_freeze.rs`
- Modify: `src/research/microstructure_edge.rs`

1. Add required context fields to configuration and signatures.
2. Include the fields in canonical hashing.
3. Populate exact normalized context in `build_freeze_window_metrics`.
4. Bump the freeze state schema to v3.
5. Run focused tests until green.

### Task 3: Start isolated forward validation

**Files:**
- Modify: `config.yaml`
- Modify: `src/config/research.rs`
- Modify: `src/config/tests.rs`

1. Change default and configured state paths to v3.
2. Version the configured candidate to v2 with `market_session: US` and `volatility_bucket: Low`.
3. Use a new freeze boundary so prior discovery rows cannot enter validation.
4. Keep automatic Paper and Live registration disabled.

### Task 4: Verify behavior

**Files:**
- Test: `tests/microstructure_freeze.rs`
- Test: `src/config/tests.rs`

1. Run `cargo test --test microstructure_freeze`.
2. Run focused config tests.
3. Run `cargo fmt --check` and `cargo test`.
4. Run a completed-window `microstructure-freeze-update` against a temporary v3 state and verify generated signatures carry session and volatility.
