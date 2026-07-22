# MSR Event Deduplication Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Count one `MSR-REV-LONG` opportunity per ten-minute settlement window and make official Alpha reports cluster historical observations on that same horizon.

**Architecture:** Add a narrow pending-window guard to the Alpha context collector without changing the append-only CSV schema. Change only the `alpha-context-edge` CLI default to 600-second clustering; retain an explicit override for exploratory analysis.

**Tech Stack:** Rust, clap, serde, existing Alpha context collector and report tests.

---

### Task 1: Reproduce overlapping MSR registration

**Files:**
- Modify: `src/app/alpha_context_samples.rs`

1. Add a unit test with an existing pending `MSR-REV-LONG` sample and a rearmed matching signal.
2. Assert that the sample is blocked before 600 seconds and allowed at/after the boundary.
3. Run the focused unit test and confirm it fails because pending samples are not currently consulted during registration.

### Task 2: Add the ten-minute collector guard

**Files:**
- Modify: `src/app/alpha_context_samples.rs`

1. Add a small helper that checks whether an MSR signal has an overlapping pending settlement window.
2. Call it before `register_signal_once` in `observe_decision`.
3. Leave all other Alpha rules and signal rearm behavior unchanged.
4. Run the focused tests and confirm they pass.

### Task 3: Make formal reporting use ten-minute clusters

**Files:**
- Modify: `src/main.rs`
- Modify: `src/research/alpha_context.rs`
- Modify: `README.md`

1. Extend the CLI parsing test to expect `cluster_gap_sec: 600` when omitted.
2. Run the test and confirm it fails with the current 5-second default.
3. Change the Alpha context CLI default to 600 seconds.
4. Add a regression test proving a context change inside one rule event does not create another independent sample.
5. Cluster by rule and direction before assigning the first observed context to each event group.
6. Document that raw rows are audit observations and formal statistics use ten-minute event clusters.
7. Run the focused report and CLI tests and confirm they pass.

### Task 4: Verify and activate

**Files:**
- No further production files expected.

1. Run the focused Alpha context collector and CLI tests.
2. Run `cargo fmt --check`.
3. Run `cargo test`.
4. Build the release binary.
5. Restart the clean research runtime.
6. Verify process health and confirm newly registered MSR samples do not overlap within 600 seconds.
