# Open Interest Reliability Hardening Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make shared Binance OI resilient to cold-connection failures and make old-producer incompatibility distinguishable from a genuine upstream outage.

**Architecture:** The liquidity engine remains the single live OI owner. Its state machine retains the last-good exchange observation, publishes three-state availability plus request diagnostics, and never blocks base liquidity readiness. Crowd Entry consumes the versioned snapshot contract and reports an old producer once without starting another Binance poller.

**Tech Stack:** Rust, Tokio, Reqwest, Serde, Axum tests, Cargo.

---

### Task 1: Version and three-state OI contract

**Files:**
- Modify: `src/open_interest.rs`
- Modify: `src/liquidity/service/api.rs`
- Modify: `src/liquidity/service/mod.rs`
- Test: `src/open_interest.rs`
- Test: `src/liquidity/engine/tests.rs`

**Step 1: Write failing tests**

Add tests proving that a successful fresh point is `healthy`, a failed refresh with a fresh retained point is `degraded_usable`, and a missing or stale point is `unavailable`. Add a recorded-payload test proving an absent contract version decodes as zero.

**Step 2: Run tests and verify RED**

Run `cargo test open_interest --lib` and confirm compilation/test failure because the availability and diagnostic fields do not exist.

**Step 3: Implement the minimal state contract**

Add a serde snake-case availability enum, contract-version constant, attempt/success timestamps, latency, attempts, failure count, and error-kind fields. Derive availability from freshness plus the latest request result. Surface the fields through liquidity health without adding OI to `high_confidence_ready`.

**Step 4: Run tests and verify GREEN**

Run `cargo test open_interest --lib` and `cargo test api_snapshot --lib`.

### Task 2: Request diagnostics and resilient retry policy

**Files:**
- Modify: `src/open_interest.rs`
- Modify: `src/exchange/binance_rest.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Test: `src/open_interest.rs`
- Test: `src/config.rs`

**Step 1: Write failing tests**

Add tests for timeout classification, HTTP 429/418/5xx classification, consecutive failure accumulation, and recovery reset. Add configuration assertions for the eight-second OI timeout and 1/2/5-second retry policy.

**Step 2: Run tests and verify RED**

Run the named focused tests and confirm they fail for the missing classifications/defaults.

**Step 3: Implement minimal diagnostics**

Measure every attempt with a monotonic clock. Preserve a stable error kind in `OiRefreshOutcome`, include HTTP status in Binance request errors, and apply the new timeout/retry defaults. Keep one request in flight and retain the existing shared Reqwest client.

**Step 4: Run tests and verify GREEN**

Run `cargo test open_interest --lib` and the focused config tests.

### Task 3: Explicit old-producer diagnosis in Crowd Entry

**Files:**
- Modify: `src/crowd_entry/client.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Test: `src/crowd_entry/client.rs`
- Test: `src/crowd_entry/runtime.rs`

**Step 1: Write failing tests**

Add a test that an old health payload decodes with OI contract version zero and produces a compatibility warning classification. Add a test that the warning does not block order-book readiness. Preserve the existing test that same-timestamp OI snapshots do not create duplicate strategy observations.

**Step 2: Run tests and verify RED**

Run `cargo test crowd_entry::client --lib` and confirm the compatibility classifier is absent.

**Step 3: Implement minimal compatibility handling**

Classify OI producer compatibility from health, emit one startup warning for version zero, and continue startup. Remove the unused Crowd Entry-local OI polling configuration field and YAML key after verifying there are no remaining consumers.

**Step 4: Run tests and verify GREEN**

Run the focused Crowd Entry tests.

### Task 4: Contract and regression verification

**Files:**
- Modify only if a failing compatibility fixture requires it.

**Step 1: Format and inspect the diff**

Run `cargo fmt --check` and inspect `git diff --check` plus the complete diff for accidental strategy changes.

**Step 2: Run focused suites**

Run OI, liquidity service/engine, Crowd Entry client/runtime, and config tests.

**Step 3: Run full verification**

Run `cargo test` and `cargo build --release`.

**Step 4: Record operational handoff**

Document that the running liquidity service and Crowd Entry must be rebuilt and restarted from the same commit. Verify the health payload includes the OI contract version and availability before treating OI as restored.
