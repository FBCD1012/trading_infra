# Terminal Pulse UI Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a compact, color-aware terminal pulse UI with safe plain-text fallback.

**Architecture:** Shell startup scripts share `scripts/lib/terminal_ui.sh`; Rust runtime output uses pure display styling helpers. Effects are enabled only for a TTY and never enter Telegram, CSV, or JSON output.

**Tech Stack:** Bash, ANSI escape sequences, Rust `std::io::IsTerminal`, existing CLI display module.

---

### Task 1: Shared shell terminal helper

**Files:**
- Create: `scripts/lib/terminal_ui.sh`
- Modify: `scripts/start_alpha_paper_fast.sh`
- Modify: `scripts/start_alpha_paper_test.sh`
- Modify: `scripts/start_strategy_display.sh`
- Modify: `scripts/start_services.sh`
- Test: `tests/start_services_script.rs`

1. Write failing tests for plain fallback, forced color, and script reuse.
2. Run focused tests and confirm RED.
3. Implement shared color labels and compact startup helpers.
4. Run focused tests and confirm GREEN.

### Task 2: Runtime output styling

**Files:**
- Modify: `src/app/display.rs`
- Modify: `src/app/runtime.rs`
- Test: `src/app/tests.rs`

1. Write failing tests that effects add ANSI only when enabled.
2. Run focused tests and confirm RED.
3. Add TTY/NO_COLOR detection and style heartbeat/map notices at print time.
4. Keep all serialized and alert text plain.
5. Run focused tests and confirm GREEN.

### Task 3: Verification

1. Run `bash -n` for all changed scripts.
2. Run `cargo fmt --check`.
3. Run `cargo test --test start_services_script`.
4. Run `cargo test -q`.
