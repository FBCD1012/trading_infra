# Crowd Entry Restored Freeze Card Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Print one auditable restored-freeze card when Crowd Entry restarts with a still-pending frozen ten-minute signal.

**Architecture:** Add a pure formatter in `display.rs` that consumes the durable Monte Carlo settlement payload and current time. In `runtime.rs`, retain the newest unexpired pending payload during bootstrap and print the card once after the ready line; do not touch lifecycle, probability, or settlement behavior.

**Tech Stack:** Rust, Cargo unit tests, existing Crowd Entry settlement payloads.

---

### Task 1: Specify the restored freeze card

**Files:**
- Modify: `src/crowd_entry/display.rs`
- Test: `src/crowd_entry/display.rs` unit tests

**Step 1: Write the failing test**

Create a pending payload with frozen UP 57.8%, signal price 64,787.20, eight eligible settlements, and a target 420 seconds after `now_ms`. Assert that `format_restored_freeze_card` contains `[恢复冻结]`, both probabilities, the dominant direction, honest structural status, sample count, trigger price, remaining seconds, and the restart explanation.

**Step 2: Verify RED**

Run:

```bash
cargo test restored_freeze_card_explains_recovered_pending_signal -- --nocapture
```

Expected: compilation failure because `format_restored_freeze_card` does not exist.

**Step 3: Implement the pure formatter**

Add:

```rust
pub fn format_restored_freeze_card(
    symbol: &str,
    payload: &CrowdEntryMonteCarloSettlementPayload,
    now_ms: i64,
) -> Option<String>
```

Return `None` for expired payloads. Prefer `final_probability`; fall back to raw Monte Carlo probabilities and label them uncalibrated. Render one boxed card with no strategy side effects.

**Step 4: Verify GREEN**

Run the focused test and expect one passing test.

### Task 2: Print the card once during restart bootstrap

**Files:**
- Modify: `src/crowd_entry/runtime.rs:337-425`
- Test: `src/crowd_entry/runtime.rs` unit tests

**Step 1: Write the failing selector test**

Add a pure `newest_unexpired_payload` helper test proving it ignores expired tasks and selects the newest still-pending signal.

**Step 2: Verify RED**

Run:

```bash
cargo test newest_unexpired_payload_selects_the_restored_signal -- --nocapture
```

Expected: compilation failure because the helper does not exist.

**Step 3: Implement bootstrap wiring**

Capture `now_ms` once, select and clone the newest unexpired payload before moving all pending payloads into path restoration, print the ready line, then print `format_restored_freeze_card` exactly once when present.

**Step 4: Verify GREEN**

Run the focused runtime and display tests and expect them to pass.

### Task 3: Verify and deploy

**Files:**
- Verify: `src/crowd_entry/display.rs`
- Verify: `src/crowd_entry/runtime.rs`

**Step 1:** Run `cargo fmt --check`.

**Step 2:** Run `cargo test`.

**Step 3:** Run `cargo build --release`.

**Step 4:** Gracefully stop the current Crowd Entry process and restart the same command with the rebuilt release binary.

**Step 5:** Verify there is exactly one process and inspect startup output for `[恢复冻结]` when an unexpired task exists.
