# Alpha Window Single Trigger and Latest Path Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the aligned Alpha window tracker the sole trigger-lifecycle owner while retaining the first entry anchor and the latest in-window path state.

**Architecture:** Extend `AlphaWindowTrigger` with the latest evaluated candidate, updating it on every observation without changing the initial trigger fields. Change `AlphaContextSampleCollector` to register only `MarketDecision::alpha_triggered_now`, removing raw-match rearm and the MSR-only cooldown.

**Tech Stack:** Rust, serde, Cargo unit and integration tests.

---

### Task 1: Preserve the latest candidate in the window trigger

**Files:**
- Modify: `src/alpha/window_event.rs`

**Step 1: Write the failing test**

Extend `repeated_raw_matches_create_one_trigger_in_the_same_window` so the rebound candidate has a different score/reason and assert that:

- `initial_candidate` still contains the first score/reason;
- `latest_candidate` contains the rebound score/reason;
- `triggered_at_ms` and `entry_price` remain unchanged.

**Step 2: Run test to verify it fails**

Run: `cargo test alpha::window_event::tests::repeated_raw_matches_create_one_trigger_in_the_same_window --lib`

Expected: FAIL because `AlphaWindowTrigger` has no `latest_candidate`.

**Step 3: Write minimal implementation**

Add a serde-compatible `latest_candidate: AlphaCandidate` field and replace it whenever an existing trigger key is observed. Initialize it to the first candidate.

**Step 4: Run test to verify it passes**

Run the focused test again.

Expected: PASS.

### Task 2: Register Alpha Context from first window triggers only

**Files:**
- Modify: `src/app/alpha_context_samples.rs`

**Step 1: Write the failing tests**

Add collector tests proving:

- `matched -> missed -> matched` decisions in one window register one kernel task;
- a trigger in the next window registers a second task;
- two distinct simultaneous triggers register two tasks.

Build decisions with `alpha_triggered_now` populated by the window tracker rather than relying on raw `alpha_candidates`.

**Step 2: Run tests to verify they fail**

Run: `cargo test alpha_context_samples --lib`

Expected: the rebound case currently creates a second registration or the new helper assertion fails because the collector ignores `alpha_triggered_now`.

**Step 3: Write minimal implementation**

- Iterate `decision.alpha_triggered_now`.
- Match each trigger back to its current candidate for contextual fields, falling back to its initial candidate.
- Use the trigger ID as the stable sample ID.
- Use `triggered_at_ms` and `entry_price` as immutable sample anchors.
- Remove `active_signals`, `rearm_missing_signals`, `register_signal_once`, and the MSR-only cooldown from registration ownership.

**Step 4: Run focused tests**

Run: `cargo test alpha_context_samples --lib`

Expected: PASS.

### Task 3: Verify integration and serialization

**Files:**
- Test: `src/app/tests/window_event.rs`
- Test: `src/app/tests/paper.rs`
- Test: `src/alpha/window_event.rs`

**Step 1: Run related tests**

Run:

```bash
cargo test window_event --lib
cargo test alpha_context --lib
cargo test paper --lib
```

Expected: PASS.

**Step 2: Run formatting and compilation**

Run:

```bash
cargo fmt --check
cargo check
```

Expected: PASS with no new warnings caused by this change.

**Step 3: Run the project test suite**

Run: `cargo test`

Expected: PASS, or report unrelated pre-existing failures with exact evidence.

