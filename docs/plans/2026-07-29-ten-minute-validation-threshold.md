# Ten-Minute Future Validation Threshold Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the clean v4 shadow-validation target 144 independent events and keep the CLI synchronized with configuration.

**Architecture:** Treat the change as governance only. Update Rust defaults and the checked-in YAML, then make the display consume the configured value instead of owning a separate target.

**Tech Stack:** Rust, serde YAML configuration, Bash, embedded Python, Rust tests.

---

### Task 1: Lock The Thresholds With Failing Tests

**Files:**
- Modify: `src/config/tests.rs`
- Modify: `tests/start_services_script.rs`

1. Change config expectations from 300/75 to 144/36.
2. Add a script assertion that the display reads
   `model_validation_min_events` through `config_section_value`.
3. Add a script assertion that the embedded Python receives the target instead
   of defining a numeric constant.
4. Run the focused tests and verify they fail against the current implementation.

### Task 2: Implement The Governance Thresholds

**Files:**
- Modify: `src/config/research.rs`
- Modify: `config.yaml`

1. Change Rust defaults to 144 future events and 36 actionable events per phase.
2. Change the checked-in YAML to the same values.
3. Run the focused config test and verify it passes.

### Task 3: Make CLI Display Configuration-Driven

**Files:**
- Modify: `scripts/start_ten_minute_pricing_display.sh`

1. Read `model_validation_min_events` from `ten_minute_candidate_mining`.
2. Pass the value into the embedded Python renderer.
3. Remove the hard-coded validation target.
4. Run the focused script test and verify it passes.

### Task 4: Verify

1. Run focused config, script, and candidate-state tests.
2. Run `cargo fmt --check`.
3. Run `git diff --check`.
4. Run the full test suite.
