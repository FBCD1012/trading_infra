# Live Entry Wall CLI Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a prospective, durable actual-entry-plus-ten-minute pairing stream to the existing research collection CLI without opening another Binance connection or changing model decisions.

**Architecture:** Preserve Raw Tape commit provenance on journaled aggregate trades through infra, runtime, core HTTP snapshots, and the research collector. A bounded prospective state machine selects exact entry and target trades, joins sealed same-wall V2 evidence, persists immutable results, and publishes one compact CLI line. Missing or discontinuous evidence fails closed.

**Tech Stack:** Rust, serde/serde_json, chrono, existing Raw Tape and liquidity HTTP snapshot, Python unittest for terminal scripts.

---

## Task 1: Carry committed-frame provenance through the liquidity snapshot

**Files:**
- Modify: `crates/trading-core/src/liquidity_service.rs`
- Modify: `crates/trading-infra/src/binance_ws.rs`
- Modify: `crates/trading-runtime/src/liquidity_monitor.rs`
- Modify: `crates/trading-runtime/src/liquidity_ingest.rs`
- Modify: `crates/trading-runtime/src/liquidity_engine_snapshot.rs`
- Test: `crates/trading-runtime/tests/liquidity_source_identity.rs`

1. Add failing tests proving a committed frame's generation, ingress sequence, receive time, durable time, source, and SHA survive through `AggTradeSnapshot`; prove older JSON without the field still decodes.
2. Run the focused tests and confirm the expected missing-field/propagation failures.
3. Add one shared serializable provenance value and optional fields on the infra event, runtime sample, and core snapshot.
4. Populate it only from `CommittedMarketRawFrame`; leave direct websocket events unqualified.
5. Re-run focused tests and format only changed Rust files.

## Task 2: Build the prospective exact-pair state machine

**Files:**
- Create: `crates/trading-research/src/entry_wall_live.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `crates/trading-research/tests/entry_wall_live.rs`

1. Write failing tests for exact entry selection, exact target selection, two-second bounds, duplicate polling, and multiple simultaneous windows.
2. Add failing tests for missing provenance, aggregate-ID gaps, ingress-sequence gaps, generation changes, restart during hold, and missing V2 wall evidence.
3. Implement a bounded collector that retains a short trade buffer plus active holds and delegates final record construction to the existing `entry_wall_pair` contract.
4. Ensure all failures create explicit immutable rejection records and never fabricate continuity.
5. Re-run the focused test target.

## Task 3: Persist immutable records and a compact report

**Files:**
- Modify: `crates/trading-research/src/entry_wall_live.rs`
- Test: `crates/trading-research/tests/entry_wall_live.rs`

1. Add failing tests for atomic report publication, immutable sealed records, restart rejection, and count restoration.
2. Store finalized records under `entry_wall_v1/windows/<window_start>.json` using create-new semantics.
3. Publish a compact report atomically with settled, pending, rejected, eligible-wall, and latest-settlement fields.
4. On open, reject unresolved persisted holds and preserve all completed records.
5. Re-run focused tests.

## Task 4: Integrate with the existing continuous collection loop

**Files:**
- Modify: `crates/trading-research/src/continuous_depth_collection.rs`
- Modify: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`
- Test: `crates/trading-research/tests/continuous_depth_collection.rs`
- Test: `crates/trading-research/tests/wall_process_collection.rs`

1. Add failing integration tests showing context registration and repeated HTTP trade observations produce one exact live pair after settlement.
2. Feed each fresh `recent_agg_trades` snapshot into the collector before context/settlement processing.
3. Join only sealed same-wall V2 evidence from the existing process output; never substitute legacy or missing evidence.
4. Flush the live pairing report during normal shutdown without waiting for archive rotation.
5. Re-run focused tests.

## Task 5: Add one stable CLI line

**Files:**
- Modify: `crates/trading-research/src/continuous_depth_collection.rs`
- Modify: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`
- Modify: the existing multichain terminal renderer located by `scripts/tests/test_multichain_terminal.py`
- Test: `scripts/tests/test_fixed_joint_compact_terminal.py`
- Test: `scripts/tests/test_multichain_terminal.py`

1. Change tests first to require one `入场后10m` line containing settled, pending, rejected, eligible-wall, and latest result.
2. Generalize compact drawing from a fixed five-line array to a slice/vector without introducing scrolling.
3. Render no probability or trade instruction for this unvalidated target.
4. Run the two Python terminal test files and relevant Rust panel tests.

## Task 6: Verify boundaries and hand off

**Files:**
- Modify if needed: `docs/research/2026-10-18-live-entry-wall-cli.md`

1. Run focused Rust tests for provenance, exact pairing, collection integration, and panel rendering.
2. Run relevant Python launcher/terminal tests and shell syntax checks for any changed scripts.
3. Run `cargo check --offline --workspace --all-targets`.
4. Run the broad workspace tests; distinguish new failures from known unrelated architecture/dirty-tree failures.
5. Inspect the resulting CLI/report contract and document the exact start command, evidence limits, and no-trade status.
