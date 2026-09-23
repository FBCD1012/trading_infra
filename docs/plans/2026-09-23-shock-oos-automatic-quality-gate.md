# Shock OOS Automatic Quality Gate Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Automatically pause Shock Future OOS derived sampling when a required market-data lane loses execution-grade quality, keep Raw Tape durable ingestion alive, recover only after a stable warmup, quarantine ineligible derived rows without rewriting evidence, and render an operationally accurate CLI.

**Architecture:** Add a deterministic supervisor state machine and health contract in `trading-research`, expose it through a small probe CLI consumed by the launcher, and keep the Bash launcher responsible only for process composition. Add an append-only quality ledger beside the existing OOS outputs. The OOS renderer consumes authoritative supervisor and quality counts; it does not infer admission from cosmetic progress counters.

**Tech Stack:** Rust, Tokio, Serde/JSONL, Bash, existing Liquidity HTTP contracts, existing observability and Raw Tape infrastructure.

---

### Task 1: Freeze the automatic quality-gate state machine

**Files:**
- Create: `crates/trading-research/src/shock_oos_supervisor.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `crates/trading-research/src/shock_oos_supervisor.rs`

1. Write failing tests for healthy startup, 10-second degradation grace, cooldown-aware pause, capped 5/10/30/60-second retry, and 30-second stable recovery.
2. Run `cargo test -p trading-research shock_oos_supervisor -- --nocapture` and confirm the new tests fail because the state machine does not exist.
3. Implement `SupervisorState`, `MarketQualitySnapshot`, `SupervisorPolicy`, `SupervisorDecision`, and a pure `advance()` transition function using explicit monotonic millisecond inputs.
4. Treat depth, aggTrade, bookTicker, futures and liquidation transport as required; keep OI as a non-blocking diagnostic.
5. Re-run the focused tests and commit.

### Task 2: Add the source-health probe and launcher supervision loop

**Files:**
- Create: `crates/trading-research/src/bin/shock_oos_health_probe.rs`
- Create: `scripts/lib/shock_oos_supervisor.sh`
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `tests/start_services_script.rs`

1. Write failing architecture/script tests requiring the probe, supervisor helper, Raw Tape preservation, grace/stability settings, dynamic REST cooldown parsing, and no hard exit on a recoverable feed failure.
2. Add probe fixture tests that convert Liquidity v1/v2 health plus REST gateway status into one `MarketQualitySnapshot` JSON result with stable blocker codes.
3. Implement the release probe binary and shell helper.
4. Refactor the launcher so Liquidity/Raw Tape starts once, OOS starts only after 30 seconds of full-grade health, stops after the grace period, and restarts from the next complete event after recovery. Never stop a reused or owned Liquidity process during recoverable pauses.
5. Verify `bash -n`, the focused Rust tests, and `cargo test --test start_services_script shock_oos -- --nocapture`, then commit.

### Task 3: Add append-only sample-quality classification

**Files:**
- Create: `crates/trading-research/src/shock_oos_quality.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Test: `crates/trading-research/src/shock_oos_quality.rs`

1. Write failing tests for `QUALIFIED_JOINT`, `TRADE_BASELINE_ONLY`, and `QUARANTINED`, including a missing-wall case that remains valid for the baseline but not for joint research.
2. Write failing tests proving ledger append is idempotent by record identity and does not modify the source JSONL.
3. Implement versioned `shock_oos_quality_decision.v1` rows with record identity, decision time, evidence tier, eligibility, blocker list, protocol and build SHA.
4. On startup, classify existing records deterministically and append only missing decisions; classify new records as they are persisted.
5. Ensure reports count joint-valid and quarantined rows from the ledger rather than deleting records. Run focused tests and commit.

### Task 4: Replace misleading progress bars with authoritative operational counts

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Test: `crates/trading-research/src/shock_candidate_oos.rs`

1. Update snapshot tests first to require runtime state, recovery countdown/stability, Raw Tape status, valid/pending/quarantined counts, qualified V6 events and independent ten-minute windows.
2. Remove the implication that settled episode count divided by 1,000 is training completion. Keep sample totals, but label them as counts rather than model readiness.
3. Render a fixed-height, in-place terminal panel; emit durable prose only for state transitions.
4. Keep the spinner driven by new aggTrade identity and show a visibly stalled state when it stops.
5. Run all `shock_candidate_oos` tests and commit.

### Task 5: Wire supervisor state into the OOS runtime without changing model math

**Files:**
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Test: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Test: `tests/start_services_script.rs`

1. Add failing tests that no new observation freezes while the supervisor is degraded/paused and an already frozen observation preserves its real settlement disposition.
2. Pass the authoritative supervisor status file to the OOS process; reject stale or mismatched-session status.
3. Ensure a restarted OOS process recovers its append-only ledgers and starts only future complete events; it must not backfill a cross-gap joint event.
4. Verify existing model artifacts, thresholds, trigger decisions and settlement calculations are byte-for-byte unaffected in healthy fixtures.
5. Run focused integration tests and commit.

### Task 6: End-to-end failure and recovery validation

**Files:**
- Modify: `tests/start_services_script.rs`
- Create: `docs/validation/2026-09-23-shock-oos-automatic-quality-gate.md`

1. Build fake health endpoints/processes and test healthy collection, one-feed outage, grace expiry, OOS shutdown, Raw Tape process survival, REST 418 deadline wait, 30-second recovery, OOS restart and Ctrl-C cleanup.
2. Assert the quality ledger contains no joint-qualified row spanning the injected outage.
3. Assert CLI snapshots show the same blocker and countdown as the machine-readable supervisor state.
4. Record commands, binary SHA, fixture timings and results in the validation note.
5. Commit the integration validation.

### Task 7: Final verification

**Files:**
- Modify only if verification finds a scoped defect.

1. Run `cargo fmt --all -- --check`.
2. Run `cargo test -p trading-research shock_oos -- --nocapture`.
3. Run `cargo test --test start_services_script -- --nocapture`.
4. Run `cargo check --workspace --all-targets`.
5. Run `cargo test --workspace`.
6. Run `bash -n scripts/start_shock_candidate_oos_live.sh scripts/lib/shock_oos_supervisor.sh`.
7. Review `git diff --check`, `git status --short`, and the full branch diff. Do not merge, push or start the user's official collector without explicit authorization.
