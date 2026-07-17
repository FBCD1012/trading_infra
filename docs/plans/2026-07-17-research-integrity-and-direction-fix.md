# Research Integrity And Direction Fix Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Prevent test/restart contamination from entering ten-minute EV and make direction classification symmetric and event-window aware.

**Architecture:** Test isolation stays in test helpers, settlement lag enforcement stays in runtime collectors, report eligibility stays in research modules, and directional facts stay in feature/state classifiers. Existing Alpha matchers and payout logic remain unchanged.

**Tech Stack:** Rust, Tokio, CSV/JSON persistence, Cargo tests.

---

### Task 1: Isolate test storage

**Files:**
- Modify: `src/app/tests/helpers.rs`
- Modify: `src/app/tests/microstructure_samples.rs`
- Test: `tests/start_services_script.rs` or focused app tests

1. Add a failing test proving test collectors do not point at `logs/`.
2. Give every test collector temporary state, markout, alpha-context, pending, and SLO paths.
3. Verify tests cannot create production pending rows.

### Task 2: Reject late settlements

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Modify: `src/app/microstructure_samples.rs`
- Modify: `src/app/alpha_context_samples.rs`
- Modify: focused collector tests

1. Add `max_markout_lag_ms` with a 5000ms default.
2. Add failing restart tests where overdue pending samples are dropped and recorded to SLO instead of written as markouts.
3. Apply the same rule to microstructure and Alpha-context collectors.

### Task 3: Exclude existing late rows from research

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/research/alpha_context.rs`
- Modify: `src/research/three_state_backtest.rs`
- Modify: CLI construction in `src/main.rs`
- Modify: research tests

1. Add failing report tests containing one on-time and one late row.
2. Filter records with missing or excessive lag from formal v3 conclusions.
3. Report excluded-lag counts so contamination remains visible.

### Task 4: Make direction evidence symmetric

**Files:**
- Modify: `src/features/regime.rs`
- Modify: `src/features/engine.rs` tests
- Modify: `src/state/classifier.rs` tests

1. Add failing tests for equal and opposite Supertrend/return/flow evidence.
2. Resolve balanced conflict to `Range`; never let branch order choose short.
3. Add confidence only when CVD and depth contain no opposing evidence.
4. Let a 5bps event-window move with short-cycle confirmation override stale 35K bias.

### Task 5: Runtime consistency and stream bounds

**Files:**
- Modify: `src/app/runtime.rs`
- Modify: `src/app/liquidity_events.rs`
- Modify: focused runtime/stream tests

1. Enrich heartbeat regime from the same liquidity snapshot used by scans.
2. Reject oversized unterminated event frames.
3. Treat clean stream EOF as a reconnectable error so the existing one-second backoff applies.

### Task 6: Archive and clean current contaminated rows

1. Detect whether services are writing active CSVs.
2. If stopped, archive affected CSV/pending files into a verified compressed runtime-reset artifact.
3. Remove rows whose timestamps are synthetic or whose markout lag exceeds the configured limit.
4. Regenerate formal reports from the cleaned inputs.
