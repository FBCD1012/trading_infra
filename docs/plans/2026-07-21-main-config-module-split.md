# Main And Config Module Split Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Split the binary entry point and configuration facade into ownership-based modules while preserving all observable behavior.

**Architecture:** Keep `main.rs` and `config.rs` as stable facades. Move contiguous declarations and implementations into private child modules, then re-export only the public configuration types already exposed by the facade.

**Tech Stack:** Rust, Clap, Serde, Tokio, Cargo test.

---

### Task 1: Lock Baseline Behavior

**Files:**
- Test: `src/main.rs`
- Test: `src/config.rs`

1. Run the embedded binary CLI tests and record the result.
2. Run the configuration tests and record the result.
3. Do not edit production code until both baselines pass.

### Task 2: Split Main CLI And Tests

**Files:**
- Modify: `src/main.rs`
- Create: `src/main/cli.rs`
- Create: `src/main/tests.rs`

1. Move Clap declarations and value conversions into `cli.rs` without changing attributes.
2. Move the existing test module into `tests.rs` without changing assertions.
3. Run the binary CLI tests and verify they remain green.

### Task 3: Split Main Dispatch

**Files:**
- Modify: `src/main.rs`
- Create: `src/main/dispatch.rs`

1. Move config loading, command dispatch, and dispatch-only helpers into `dispatch.rs`.
2. Keep `main.rs` limited to tracing setup, parsing, and one dispatch call.
3. Run the binary CLI tests and compile all targets.

### Task 4: Split Configuration Domains

**Files:**
- Modify: `src/config.rs`
- Create: `src/config/polymarket.rs`
- Create: `src/config/research.rs`
- Create: `src/config/strategy.rs`
- Create: `src/config/alert.rs`

1. Extract one domain at a time and re-export its existing public types.
2. Keep Serde attributes and default helper implementations with their owning types.
3. Run configuration tests after every domain extraction.

### Task 5: Split Configuration Tests

**Files:**
- Modify: `src/config.rs`
- Create: `src/config/tests.rs`

1. Move existing tests without changing assertions or fixtures.
2. Run all configuration tests.

### Task 6: Full Verification

**Files:**
- Verify all changed files.

1. Run `cargo fmt --all -- --check`.
2. Run `cargo clippy --quiet --all-targets`.
3. Run `cargo test --quiet`.
4. Run `git diff --check`.
5. Report line counts and confirm strategy/schema behavior did not change.
