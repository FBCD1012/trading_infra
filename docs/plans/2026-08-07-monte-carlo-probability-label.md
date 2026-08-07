# Monte Carlo Probability Label Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the Crowd Entry terminal card identify the Monte Carlo settlement probability and dominant direction unambiguously.

**Architecture:** Keep the simulation and decision structures unchanged. Add a small display formatter that maps UP/DOWN probabilities and the UP confidence interval into a dominant-side conclusion block, then rename the crowd activation line.

**Tech Stack:** Rust, existing Crowd Entry display module, Rust unit and process tests.

---

### Task 1: Lock the desired terminal text with a failing test

**Files:**
- Modify: `src/crowd_entry/display.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`

1. Change the existing card assertions to require `蒙特卡洛结算概率`, the dominant side marker, dominant-side confidence interval, and explicit uncalibrated research conclusion.
2. Require `散户激活分布` and reject the ambiguous `散户方向概率` label.
3. Run `cargo test monte_carlo_contract_card_is_one_quiet_path_decision_snapshot --lib` and confirm it fails because the new labels are absent.

### Task 2: Implement the narrow display formatter

**Files:**
- Modify: `src/crowd_entry/display.rs`

1. Add a pure formatter for UP/DOWN terminal probability output.
2. Select UP or DOWN as the dominant side without changing the underlying values.
3. Complement the existing UP interval when DOWN is dominant.
4. Replace the old contract-probability and confidence-interval lines with the explicit three-line conclusion block.
5. Rename the crowd activation distribution line.

### Task 3: Verify display and regression safety

**Files:**
- Test: `src/crowd_entry/display.rs`
- Test: `tests/crowd_entry_forecast_process.rs`

1. Run focused display tests.
2. Run the process test to verify terminal output.
3. Run `cargo fmt --check` and `cargo test --all-targets`.
4. Build the release binary with `cargo build --release`.
