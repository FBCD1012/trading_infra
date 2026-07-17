# Clean Research Start Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Provide one foreground command that stops only this project's stale trading services and starts the current v3 research collector.

**Architecture:** Add a thin shell wrapper around `scripts/start_services.sh`. The wrapper identifies the configured project port, refuses to touch listeners that are not `trading_system`, stops stale project binaries, then delegates to the existing service lifecycle so its trap still owns cleanup. It does not delete or rewrite historical v2 data.

**Tech Stack:** Bash, `lsof`, `pgrep`, existing Rust service launcher, Rust script-contract tests.

---

### Task 1: Lock the launcher contract

**Files:**
- Create: `scripts/start_clean_research.sh`
- Test: `tests/start_services_script.rs`

Write tests for Bash syntax, v3 path visibility, scoped stale-process cleanup, and delegation to `start_services.sh`.

### Task 2: Implement scoped cleanup and startup

Create the wrapper with configurable `CONFIG_PATH`, `BIND_ADDR`, and `RELEASE`, reject non-`trading_system` listeners, stop matching project binaries, and `exec` the existing launcher with a quiet `--release` default. Verbose tick diagnostics remain opt-in through `VERBOSE=1`.

### Task 3: Verify the launcher

Run `bash -n`, the focused script integration tests, `cargo fmt --check`, `git diff --check`, and the full `cargo test` suite. Do not run the long-lived launcher in the verification process.
