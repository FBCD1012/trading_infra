# BTC Options Current Structure Dashboard Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace ten-minute terminal output with a stable live panel showing current strike concentrations, their quantities, and an auditable options-structure conclusion.

**Architecture:** Add pure current-structure derivation beside the existing portrait analysis, render it through a terminal-width-safe display function, and let the binary choose an in-place TTY renderer or line-oriented non-TTY output. Keep persistence schemas and collection sources unchanged; aggregate historical Block incompatibilities at the orchestration boundary.

**Tech Stack:** Rust, serde, std terminal detection/ANSI controls, existing trading-research integration tests.

---

### Task 1: Derive current strike concentration facts

**Files:**
- Modify: `crates/trading-research/src/btc_options/analysis.rs`
- Test: `crates/trading-research/tests/btc_options_analysis.rs`

1. Write failing tests that select the maximum total-OI node and maximum gamma-OI node, preserving total/Call/Put quantities and BPS distance from spot.
2. Run `cargo test -p trading-research --test btc_options_analysis current_structure -- --nocapture` and confirm failure because the derivation API is absent.
3. Add `BtcOptionsCurrentStructureV1`, concentration node facts and a pure `derive_current_options_structure` function.
4. Treat absent spot or empty/non-positive concentration sets as missing facts rather than numeric zero.
5. Re-run the focused tests and commit the pure derivation.

### Task 2: Add deterministic structural conclusion

**Files:**
- Modify: `crates/trading-research/src/btc_options/analysis.rs`
- Test: `crates/trading-research/tests/btc_options_analysis.rs`

1. Write failing table tests for bearish quorum, bullish quorum, conflicting evidence, neutral evidence and insufficient data.
2. Confirm the tests fail before implementation.
3. Add the five-state conclusion enum and structured evidence reasons using the approved OI/volume/skew thresholds.
4. Verify concentration location is not included as a directional vote.
5. Run the focused test target and commit.

### Task 3: Build the fixed-height dashboard

**Files:**
- Modify: `crates/trading-research/src/btc_options/display.rs`
- Test: `crates/trading-research/tests/btc_options_collector.rs`

1. Write failing golden assertions for the six dashboard rows, quantity units, conclusion, evidence, missing-data text and a conservative maximum row width.
2. Confirm failure against the current ten-minute renderer.
3. Implement a fixed-row renderer using current-structure facts; remove ten-minute bands and large-trade-window fields from the primary view.
4. Add an ANSI in-place renderer for TTY output and a plain single-snapshot renderer for redirected output.
5. Run focused display tests and commit.

### Task 4: Aggregate historical Block incompatibilities

**Files:**
- Modify: `crates/trading-research/src/bin/btc_options_research.rs`
- Test: `crates/trading-research/tests/btc_options_collector.rs`

1. Add a failing launcher/display regression proving multiple expired unknown Block contracts produce one aggregate health fact, not one line per record.
2. Confirm failure with the current per-record warning behavior.
3. Count unknown/expired Block normalization failures during each REST refresh and pass the count to the dashboard health row.
4. Preserve current active-contract Block collection, deduplication and persistence behavior.
5. Verify focused collector, large-trade and persistence tests and commit.

### Task 5: End-to-end verification

**Files:**
- Modify only if verification exposes a defect.

1. Run `cargo fmt --all -- --check`.
2. Run `cargo check --workspace`.
3. Run `cargo test --workspace --quiet` outside the sandbox where local socket tests require it.
4. Run `bash -n scripts/start_btc_options_research.sh` and `git diff --check`.
5. Perform a bounded live smoke run and verify the panel updates in place, no ten-minute panel is displayed, zero is labelled as a current refresh fact, and historical unknown Blocks are summarized.
6. Commit any verification-only correction separately.

