# Ten-Minute Governance Hash Separation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Raise ten-minute model evidence gates and separate reusable data identity from changeable governance policy.

**Architecture:** Keep `protocol_hash` as the data-only identity consumed by samples, markouts, fair models, and strict loaders. Add a separate governance hash to candidate state and enforce conservative migration rules when governance changes after model freezing.

**Tech Stack:** Rust, serde JSON, YAML configuration, Rust unit and integration tests.

---

### Task 1: Lock The New Evidence Gates

**Files:**
- Modify: `src/config/tests.rs`
- Modify: `src/config/research.rs`
- Modify: `config.yaml`

1. Change config tests to require 600 training events, 120 training hours, 120
   events per UTC session, 300 future events, and 75 actionable events per phase.
2. Run `cargo test --lib config::tests::ten_minute_candidate_mining_defaults_to_research_only`
   and verify it fails with the old defaults.
3. Update Rust defaults and `config.yaml`.
4. Rerun the focused config test and verify it passes.

### Task 2: Separate Data And Governance Hashes

**Files:**
- Modify: `src/research/ten_minute_candidates/state.rs`

1. Add failing tests proving `candidate_protocol_hash` is unchanged by event-count,
   ECE, drift, and candidate-review threshold changes.
2. Add a failing test proving a separate governance hash changes for those fields.
3. Implement a data-only `candidate_protocol_hash` and a
   `candidate_governance_policy_hash`.
4. Add `governance_policy_hash` to `CandidateMiningState`.
5. Permit a governance change only while the state contains calibration
   observations but no frozen bins, model, discoveries, or candidates.
6. Reject governance changes after freezing and explain that state must be rebuilt
   from raw samples.
7. Run focused candidate-state tests.

### Task 3: Migrate Active Generated Data

**Files:**
- Generated: `logs/ten_minute_pricing_samples_v4.csv`
- Generated: `logs/ten_minute_pricing_pending_v4.json`
- Archive: `artifacts/runtime_resets/*ten_minute_hash_migration*.tar.gz`

1. Stop the all-strategy research service.
2. Archive and verify the active v4 sample, pending, and markout files.
3. Build the release binary and obtain the new data protocol hash.
4. Rewrite only the `protocol_hash` field in v4 generated records.
5. Start the research service and verify existing independent events remain
   countable and new rows use the same data hash.

### Task 4: Verify The Full System

**Files:**
- Verify all modified files.

1. Run focused config and ten-minute candidate tests.
2. Run `cargo test --lib ten_minute -- --nocapture`.
3. Run `cargo fmt --check`, `git diff --check`, and `cargo build --release`.
4. Confirm the liquidity health endpoint is Ready, High, and execution-grade.
5. Confirm the ten-minute model remains research-only and uncalibrated until all
   new evidence gates pass.
