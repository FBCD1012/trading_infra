# State-Aware Terminal Logo Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add state-aware terminal logos to the existing startup and research UI without changing strategy behavior.

**Architecture:** Keep all presentation in `scripts/lib/terminal_ui.sh`. Add a pure `ui_logo(state)` dispatcher with plain-text fallback, then call it at existing startup/research stage boundaries. No Rust strategy or data module changes are needed.

**Tech Stack:** Bash, existing terminal UI helpers, Rust shell-script tests.

---

### Task 1: Add failing terminal UI tests

**Files:**
- Modify: `tests/start_services_script.rs`

**Steps:**
1. Add tests for all supported logo states, unknown fallback, and `NO_COLOR=1` output.
2. Run the focused tests and confirm failure because `ui_logo` does not exist.

### Task 2: Implement the state logo dispatcher

**Files:**
- Modify: `scripts/lib/terminal_ui.sh`

**Steps:**
1. Add compact ASCII logo definitions for startup, warmup, ready, live, research, paper, and degraded.
2. Implement `ui_logo` with the existing color/no-color helper and neutral fallback.
3. Run the focused tests and confirm they pass.

### Task 3: Wire meaningful state boundaries

**Files:**
- Modify: `scripts/start_services.sh`, `scripts/start_alpha_paper_fast.sh`, `scripts/start_strategy_display.sh`, `scripts/watch_microstructure_edge.sh`
- Test: `tests/start_services_script.rs`

**Steps:**
1. Add startup/warmup/live/research logo calls next to existing stage output.
2. Keep heartbeat and data behavior unchanged.
3. Run shell syntax and startup output tests.

### Task 4: Verify

**Steps:**
1. Run `cargo fmt --check && cargo test`.
2. Run `bash -n` on all changed scripts.
3. Run plain and colored UI smoke tests.
4. Confirm no strategy or research CSV schema changes occurred.

