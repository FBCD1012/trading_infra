# Ten-Minute Pricing + Path Risk Joint Shadow Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a standalone, research-only Future OOS shadow that joins frozen M2/M3 terminal probabilities with raw Path Risk V2 phase forecasts, exhaustively classifies input, pricing, path, and strike-survival states, and settles the classifications without emitting a new probability.

**Architecture:** Add one `trading-research` module whose pure classifier consumes canonical upstream structs and whose lifecycle reads but never starts or mutates the M2/M3 and Path Risk producers. Persist an identity-bound independent state/CSV/report, expose a thin standalone CLI and launcher, and keep every interpretation non-actionable. First integrate the finished raw-only Path Risk V2 contracts so the joint layer imports the canonical schema rather than duplicating JSON shapes.

**Tech Stack:** Rust, serde/serde_json, existing `trading-infra` atomic storage and process locks, existing probability metrics, CSV ledgers, Bash launcher tests.

---

### Task 1: Integrate canonical raw-only Path Risk V2

**Files:**
- Merge source: commits `78b605d..1eec2de` from `codex/path-risk-raw-only-v2`
- Verify: `crates/trading-research/src/ten_minute_path_risk_v2/raw_prediction.rs`
- Verify: `crates/trading-research/src/ten_minute_path_risk_v2/raw_oos.rs`
- Verify: `tests/path_risk_v2_raw_live_golden.rs`
- Verify: `tests/path_risk_v2_raw_oos_report.rs`

**Steps:**

1. Run `git merge --no-ff codex/path-risk-raw-only-v2`.
2. Preserve Alpha retirement from `cbe5461`; preserve raw-only Path Risk contracts from `1eec2de`.
3. Verify `PathRiskV2LivePredictionV2` and `PathRiskV2FutureOosStateV2` have one canonical owner.
4. Run `cargo test --test path_risk_v2_raw_live_golden --test path_risk_v2_raw_oos_report` and require PASS.
5. Commit only genuine conflict resolutions if needed.

### Task 2: Freeze policy and input contracts

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_shadow/mod.rs`
- Create: `crates/trading-research/src/ten_minute_joint_shadow/contracts.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `tests/ten_minute_joint_shadow_contract.rs`

**Steps:**

1. Write failing tests for schema `ten_minute_pricing_path_joint_shadow.v1`, frozen thresholds, `deny_unknown_fields`, non-actionable output, probability validation, exact ten-minute windows, causal phase timing, and non-crossing path quantiles.
2. Run `cargo test --test ten_minute_joint_shadow_contract`; expect missing-module failure.
3. Implement `JointShadowPolicyV1`, `PricingPhaseInputV1`, `PathPhaseInputV1`, and `JointWindowInputV1` using canonical upstream enums and structs.
4. Run the test; expect PASS.
5. Commit with `feat: define ten minute joint shadow contracts`.

### Task 3: Classify all M2/M3 pricing relations

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_shadow/classification.rs`
- Test: `tests/ten_minute_joint_shadow_classification.rs`

**Steps:**

1. Write failing table tests for aligned UP/DOWN, strengthening, weakening, both flips, both uncertain, M2-only, M3-only, unavailable, exact thresholds, zero/one clamping, and UP/DOWN symmetry.
2. Run `cargo test --test ten_minute_joint_shadow_classification pricing_relation`; expect FAIL.
3. Implement `PricingDirectionV1` and `PricingRelationV1` with unchanged probabilities and logit movement.
4. Run the test; expect PASS.
5. Commit with `feat: classify M2 M3 pricing transitions`.

### Task 4: Classify path geometry and strike survival

**Files:**
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/classification.rs`
- Modify test: `tests/ten_minute_joint_shadow_classification.rs`

**Steps:**

1. Write failing tests for symmetric, upper/lower dominant, wide two-sided, expanding, contracting, dominance flip, phase-only, unavailable, invalid, and exact ratio/width boundaries.
2. Implement geometry using raw P80 while retaining all raw P50/P80/P95 values.
3. Write failing tests for `ProtectedP95`, `ProtectedP80`, `FragileP50ToP80`, `ExposedInsideP50`, `AlreadyWrongSide`, uncertain, unavailable, invalid, and UP/DOWN sign symmetry.
4. Implement M2 signed distance as `z_remaining * m0_volatility * sqrt(480/600)` and use the frozen M3 distance feature directly, after phase/cardinality validation.
5. Run `cargo test --test ten_minute_joint_shadow_classification`; expect PASS.
6. Commit with `feat: classify joint path geometry and strike exposure`.

### Task 5: Adapt and exactly join upstream state

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_shadow/input.rs`
- Modify: `crates/trading-research/src/ten_minute_joint_shadow/classification.rs`
- Test: `tests/ten_minute_joint_shadow_input.rs`

**Steps:**

1. Write failing tests using real canonical structs for all 16 present/missing combinations of M2, M3, Path-M2, and Path-M3.
2. Add cases for awaiting versus missing, equivalent/conflicting duplicate, stale, identity mismatch, phase mismatch, settlement mismatch, invalid probability, non-monotone quantiles, and actionable upstream data.
3. Require a structured reason vector and prove missing data never becomes 0.5 or zero excursion.
4. Run `cargo test --test ten_minute_joint_shadow_input`; expect FAIL.
5. Load M2 from `m2_live_shadow_state_v1.json` and Path Risk from `path_risk_v2_future_oos_state_v2.json`; join only exact window and target settlement.
6. Produce the approved interpretation enum while retaining every axis.
7. Run input and classification tests; expect PASS.
8. Commit with `feat: join exact pricing and path events`.

### Task 6: Add idempotent lifecycle and persistence

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_shadow/lifecycle.rs`
- Create: `crates/trading-research/src/ten_minute_joint_shadow/persistence.rs`
- Test: `tests/ten_minute_joint_shadow_lifecycle.rs`

**Steps:**

1. Write failing tests for monotonic M2→M3→settled progression, prediction-before-settlement persistence, one settlement attachment, restart recovery, no causal backfill, identity drift, ledger equality, incomplete-tail retention, and one-writer locking.
2. Run the lifecycle test; expect FAIL.
3. Implement the six design files using `OosRuntimeLayout`, atomic JSON, managed CSV, and `RecoverablePidLock` without upstream writes.
4. Run the test; expect PASS.
5. Commit with `feat: persist joint shadow lifecycle`.

### Task 7: Score settlement and build reports

**Files:**
- Create: `crates/trading-research/src/ten_minute_joint_shadow/report.rs`
- Test: `tests/ten_minute_joint_shadow_report.rs`

**Steps:**

1. Write failing tests for identical-event M2/M3 metrics, state counts, transition tables, raw P50/P80/P95 coverage/pinball by phase/side/regime, rejection counts, and complete windows.
2. Prove the report has no joint Brier or joint Log Loss because V1 emits no probability.
3. Run `cargo test --test ten_minute_joint_shadow_report`; expect FAIL.
4. Reuse shared probability metrics and group by exact window.
5. Add blockers for fewer than 1,000 complete windows, missing sessions, and fewer than 100 low/medium/high volatility windows; force `release_ready=false` and `actionable=false` in V1.
6. Run the test; expect PASS.
7. Commit with `feat: report paired joint shadow outcomes`.

### Task 8: Add standalone CLI and isolated launcher

**Files:**
- Create: `crates/trading-research/src/bin/ten_minute_joint_shadow.rs`
- Create: `scripts/start_ten_minute_joint_shadow.sh`
- Test: `tests/ten_minute_joint_shadow_cli.rs`
- Test: `scripts/tests/test_ten_minute_joint_shadow_launcher.sh`

**Steps:**

1. Write failing tests for compact M2, M3, awaiting/error, and settlement lines; unchanged probabilities/quantiles; state-change-only rendering; and `RESEARCH ONLY · NO TRADE`.
2. Require launcher signal/exit forwarding and prove it cannot start trading runtime, Liquidity, Polymarket, M2/M3, or Path Risk producers.
3. Run CLI and launcher tests; expect FAIL.
4. Implement `--m2-dir`, `--path-risk-dir`, `--output-dir`, `--policy`, `--interval-sec`, and `--once`.
5. Stop clearly after prolonged stale upstreams instead of empty polling.
6. Run `cargo test --test ten_minute_joint_shadow_cli`, `bash -n`, and launcher test; expect PASS.
7. Commit with `feat: run standalone ten minute joint shadow`.

### Task 9: Golden replay and full verification

**Files:**
- Create: `tests/ten_minute_joint_shadow_golden.rs`
- Modify: `README.md`

**Steps:**

1. Add fixed complete, partial, flip, protected, fragile, exposed, invalid, and settled fixtures; require byte-stable classification and serialization.
2. Run all seven joint-shadow test targets and the launcher test.
3. Run `cargo fmt --check`, `cargo check --workspace --all-targets`, `cargo test --workspace --all-targets`, and `git diff --check`.
4. Document input ownership, standalone command, output files, and non-actionable status without calling it a probability model.
5. Commit with `docs: document ten minute joint shadow`.

### Task 10: Read-only dry run

**Steps:**

1. Build `cargo build --release -p trading-research --bin ten_minute_joint_shadow`.
2. Run one-shot against copied canonical state fixtures and a temporary output.
3. Prove upstream mtimes do not change.
4. Start a new canonical Future OOS directory only with explicit user approval; do not stop/start producers and do not enable trading.
