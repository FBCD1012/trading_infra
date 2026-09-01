# Liquidity Vacuum Confirmation V2.1 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Publish only structurally material and temporally persistent liquidity vacuums while retaining instantaneous statistical anomalies as internal candidates.

**Architecture:** Keep local gap detection in the pure topology layer, add deterministic multi-scale density predicates before a candidate leaves that layer, then track overlapping candidates across topology snapshots in the runtime engine. The public V2 schema remains additive and compatible; no score, model training, or probability input changes are introduced.

**Tech Stack:** Rust, serde configuration, deterministic order-book topology, runtime state machine, Cargo tests.

---

### Task 1: Lock spatial materiality behavior

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/topology.rs`

1. Add a failing test proving that one four-tick gap in an otherwise dense 1000-level book is retained only as an internal anomaly and produces no material vacuum region.
2. Add a failing test proving that a contiguous low-density span bounded by recovered density remains a material candidate.
3. Run the two focused tests and verify they fail because single-gap anomalies are currently published.
4. Add multi-scale density-ratio policy fields and the minimum contiguous-span predicate.
5. Run the focused topology suite and commit.

### Task 2: Add validated configuration

**Files:**
- Modify: `crates/trading-runtime/src/config/wall_v2.rs`
- Modify: `crates/trading-runtime/src/config/tests.rs`
- Modify: `config.yaml`

1. Add failing default and validation tests for maximum density ratio, minimum span in local median gaps, and minimum persistent snapshots.
2. Verify invalid zero/out-of-range values fail.
3. Add serde defaults and validation without changing existing field meanings.
4. Wire the spatial values into `EmpiricalTopologyPolicy` and run config/topology tests.
5. Commit.

### Task 3: Confirm candidates across time

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_wall_v2/engine.rs`
- Modify: `crates/trading-runtime/tests/liquidity_wall_v2_display.rs`

1. Add a failing runtime test: one topology snapshot never publishes a vacuum.
2. Add a failing runtime test: three consecutive overlapping candidates publish exactly one region.
3. Add failing tests for transient disappearance and sequence reset.
4. Implement tracked candidate identity using side plus BPS interval overlap; publish only after the configured consecutive count.
5. Clear tracked candidates on stale input and reconnect; never carry confirmation across a sequence gap.
6. Run focused runtime tests and commit.

### Task 4: Preserve protocols and persistence

**Files:**
- Test: `crates/trading-core/tests/liquidity_wall_v2_contract.rs`
- Test: `crates/trading-infra/src/liquidity_wall_topology_v2.rs`
- Test: `tests/ten_minute_joint_wall_collection.rs`

1. Verify old snapshots and compact topology records still decode with empty vacuum regions.
2. Verify confirmed regions round-trip unchanged.
3. Verify the joint tape still stores only `vacuum_region_count` and no probability feature changes.
4. Commit only if fixtures or assertions require updates.

### Task 5: Performance and live-quality verification

**Files:**
- Modify only if a regression is found: `crates/trading-runtime/src/liquidity_wall_v2/topology.rs`

1. Run format, focused suites, workspace check, and workspace tests.
2. Run the 1000x2 release benchmark; require P95 <= 10ms and P99 <= 25ms.
3. Start an isolated temporary-root service on a non-production port without disturbing port 8787.
4. Inspect `/v2/liquidity/snapshot`; require healthy data and a materially lower published region count than the previous 309-region smoke test.
5. Stop the isolated service and report exact counts, latency, and remaining limitations. Do not merge, push, or start production processes.
