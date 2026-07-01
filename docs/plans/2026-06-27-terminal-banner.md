# Terminal Banner Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a large ASCII launcher title and remove internal sample guidance from the default startup output.

**Architecture:** The shared shell UI helper renders the banner; the Rust app controls startup content; the project skill stores durable display policy.

**Tech Stack:** Bash, Rust, project-local Codex skill Markdown.

---

### Task 1: ASCII banner

**Files:**
- Modify: `scripts/lib/terminal_ui.sh`
- Modify: `scripts/start_alpha_paper_fast.sh`
- Test: `tests/start_services_script.rs`

1. Write a failing plain/color banner test.
2. Implement `ui_banner` and replace the small stage title.
3. Run focused script tests.

### Task 2: Remove sample-reference startup text

**Files:**
- Modify: `src/app.rs`
- Test: `src/app/tests.rs`

1. Write a failing startup-summary contract test.
2. Remove only the advisory line; retain actual loaded seed counts.
3. Run focused tests.

### Task 3: Persist display policy in skill

**Files:**
- Modify: `/Users/dongqing/.codex/skills/trading-system-engineering/references/display-runtime.md`

1. Use the observed noisy startup output as the baseline failure.
2. Add the minimal internal-vs-default-display rule.
3. Validate the skill structure and re-read the edited reference.

### Task 4: Verification

1. Run changed-script syntax checks.
2. Run `cargo fmt --check`.
3. Run focused tests and `cargo test -q`.
