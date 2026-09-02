# Path Structure V2 RAW Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the recommended M2/M3-dependent collector with a model-independent T0-to-T0+600s raw path fact collector.

**Architecture:** Add versioned V2 contracts and persistence beside read-only V1 compatibility. A new collector reads only the existing Liquidity snapshot, freezes at T0, records one causal point per second, and settles after ten minutes; the one-click launcher owns Liquidity and this collector while Wall V2 persists inside Liquidity.

**Tech Stack:** Rust, serde, managed CSV ledgers, atomic JSON, Bash lifecycle coordination.

---

### Task 1: Define V2 raw contracts

- Add failing core tests for phase-free T0 observation, trajectory and settlement identity.
- Implement versioned V2 contracts and deterministic path labels.
- Preserve all V1 contracts unchanged.

### Task 2: Add V2 recorder

- Add failing tests for exact T0 freeze, no backfill, per-second idempotency, recovery and T0+600 settlement.
- Implement isolated V2 state and CSV ledgers.

### Task 3: Add pure live collector

- Add failing CLI tests proving there is no Path Risk state, model, M2 or M3 input.
- Implement Liquidity-only trade history, T0 freeze, trajectory, settlement and live single-line status.

### Task 4: Replace recommended one-click lifecycle

- Add failing shell tests requiring Liquidity + Wall V2 + Path Structure V2 RAW only.
- Update the one-click launcher, readiness checks and Ctrl-C cleanup.
- Keep the V1 launcher explicitly archival/debug-only.

### Task 5: Verify and publish locally

- Run focused core/recorder/CLI/launcher tests, workspace check and formatting.
- Build release, perform a real start/stop test, then merge to local main.
