# Research Integrity Hardening Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make event-contract returns, microstructure sampling, markout settlement, research context, and disk retention internally consistent and auditable.

**Architecture:** Introduce a shared event-contract payoff module, enrich the existing markout schema while preserving legacy rotation, and add a research layer that clusters overlapping observations before estimating Edge. Persist pending markouts beside the CSV source, report write failures through the existing SLO format, and route large research outputs through one compressed-retention utility with a global budget.

**Tech Stack:** Rust 2024, serde, chrono, clap, CSV/JSONL artifacts, system gzip, Cargo tests

---

### Task 1: Shared Event-Contract Payoff

**Files:**
- Create: `src/event_contract.rs`
- Modify: `src/lib.rs`
- Modify: `src/app/paper.rs`
- Modify: `src/app/paper_csv.rs`
- Modify: `src/risk_report.rs`
- Modify: `src/research/microstructure_edge.rs`
- Test: `src/app/tests/paper.rs`
- Test: `tests/governance_risk_slo_replay.rs`
- Test: `tests/microstructure_research.rs`

**Steps:** Write failing tests for `WIN=+0.8R`, `LOSS/FLAT=-1R`, CSV `event_result_r`, risk loading, and Edge payoff reuse. Implement one shared payoff type and make paper/risk/governance consume realized event R while retaining directional bps as diagnostics. Run focused tests.

### Task 2: Independent Event Clusters And Stability

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/main.rs`
- Test: `tests/microstructure_research.rs`

**Steps:** Write failing tests for 15-second episode clustering, non-overlapping 10-minute blocks, deterministic block bootstrap confidence intervals, two-hour window stability, positive-window ratio, and exclusion of unavailable/negative-EV candidates. Implement deterministic clustering and reporting, expose fields through the existing CLI JSON, and run focused tests.

### Task 3: Durable Markout Queue And SLO

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/app/recorder.rs`
- Test: `src/app/tests/microstructure_samples.rs`
- Test: `src/app/recorder.rs`

**Steps:** Write failing tests for pending queue restoration, atomic persistence, target/actual/lag fields, delayed settlement, and failed-write SLO observations. Persist queue changes atomically, restore at startup, include lag metadata, and route every write failure into `microstructure_storage.jsonl` instead of discarding it. Run focused tests.

### Task 4: Markout Research Context

**Files:**
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/research/microstructure_edge.rs`
- Test: `src/app/tests/microstructure_samples.rs`
- Test: `tests/microstructure_research.rs`

**Steps:** Write failing tests for VP position/POC/delta, UTC session, volatility proxy, sample latency, and orderbook age surviving from state sample through markout parsing and grouping. Extend pending and markout schemas and keep `sample_id` as the join key. Run focused tests.

### Task 5: Unified Compressed Retention

**Files:**
- Create: `src/storage.rs`
- Modify: `src/lib.rs`
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Modify: `src/liquidity/microstructure.rs`
- Modify: `src/app/csv_writer.rs`
- Modify: `src/app/logging.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Test: `tests/microstructure_upgrade.rs`
- Test: `tests/start_services_script.rs`

**Steps:** Write failing tests for compressed rotation, per-file retention, and global research budget pruning. Implement one utility that invokes `gzip` after rotation, preserves active files, and deletes oldest compressed artifacts only when the configured 8GB default budget is exceeded. Apply it to depth, decisions, state samples, markouts, and research reports. Run focused tests.

### Task 6: Full Verification

Run `cargo fmt --check`, `cargo test`, `bash -n scripts/watch_microstructure_edge.sh`, `git diff --check`, and smoke-test the Edge CLI against the current CSV. Confirm live Alpha matching rules are unchanged.
