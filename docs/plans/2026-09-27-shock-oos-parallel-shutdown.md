# Shock OOS Parallel Safe Shutdown Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make one Ctrl-C stop every owned Shock OOS process through one visible, bounded, parallel drain window.

**Architecture:** Extend the shared process-tree helper with a batch stop operation that snapshots all owned trees, requests TERM for every root before waiting, uses one deadline, then force-kills and reaps only remaining processes. The Shock OOS launcher will call this operation once and keep its second-signal emergency path.

**Tech Stack:** Bash 3.2, Rust integration tests, Unix signals.

---

### Task 1: Reproduce the sequential-shutdown contract

**Files:**
- Modify: `tests/start_services_script.rs`

1. Add a failing contract test requiring the Shock OOS cleanup function to request all owned process stops before one shared wait.
2. Run `cargo test --test start_services_script shock_oos_launcher_uses_one_parallel_shutdown_deadline` and confirm it fails because the launcher calls `stop_process_tree` sequentially.

### Task 2: Add the shared parallel process-tree shutdown primitive

**Files:**
- Modify: `scripts/lib/process_tree.sh`
- Modify: `scripts/start_shock_candidate_oos_live.sh`

1. Add a Bash 3.2-compatible helper that snapshots each supplied root, sends TERM to every root first, waits against one deadline, force-kills remaining descendants, and reaps roots.
2. Change Shock OOS cleanup to build the owned-process set and invoke the helper once.
3. Print immediate cleanup state and bounded progress without altering normal CLI rendering.
4. Re-run the focused test and confirm it passes.

### Task 3: Verify signal behavior

**Files:**
- Modify: `scripts/tests/test_shock_candidate_oos_live.sh`
- Test: `tests/start_services_script.rs`

1. Add fixture processes that record TERM and delay exit.
2. Verify one SIGINT requests all stops before any individual grace window can expire.
3. Verify a second SIGINT invokes the force path.
4. Run `bash -n scripts/lib/process_tree.sh scripts/start_shock_candidate_oos_live.sh` and the focused shell/Rust tests.

### Task 4: Regression verification

1. Run `cargo test --test start_services_script`.
2. Run `bash scripts/tests/test_shock_candidate_oos_live.sh`.
3. Run `cargo check --workspace --all-targets` if focused verification remains green.
