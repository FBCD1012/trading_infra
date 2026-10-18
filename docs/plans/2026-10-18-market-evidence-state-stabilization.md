# Market Evidence State Stabilization Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add an immutable, target-neutral microstructure evidence snapshot and a separately versioned descriptive state so source health, market facts, model routing, and prediction lifecycle can no longer masquerade as one another.

**Architecture:** `trading-core` owns the pure serialized evidence contract and validation. `trading-research` adapts existing causal rolling-entry, continuous-depth, and sampled same-wall facts into that contract, derives a non-probabilistic descriptive state, persists a sidecar, and renders it without changing any model probability. The first rollout is offline/replay-only, followed by an additive live sidecar after parity is proven.

**Tech Stack:** Rust 2024, serde/serde_json, anyhow, SHA-256 canonical identities, existing Raw Tape and research artifact readers, Cargo integration tests.

---

### Task 1: Add the immutable evidence contract

**Files:**
- Create: `crates/trading-core/src/microstructure_evidence.rs`
- Modify: `crates/trading-core/src/lib.rs`
- Create: `crates/trading-core/tests/microstructure_evidence_contract.rs`

**Step 1: Write the failing contract tests**

Cover one behavior per test:

```rust
#[test]
fn valid_snapshot_round_trips_and_has_stable_identity() { /* fixed fixture */ }

#[test]
fn evidence_available_after_as_of_is_rejected() { /* available_at_ms > as_of_ms */ }

#[test]
fn unavailable_component_requires_a_reason_and_has_no_facts() { /* fail closed */ }

#[test]
fn source_health_is_metadata_not_a_market_label() { /* no state fields in contract */ }

#[test]
fn sampled_wall_evidence_cannot_claim_complete_event_history() { /* provenance invariant */ }
```

The fixture must include 5/15/30/60-second trade horizons, price response, continuous-radius depth, optional sampled wall facts, candle context, all four clocks, source identity, and quality epoch.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test -p trading-core --test microstructure_evidence_contract
```

Expected: compilation fails because `trading_core::microstructure_evidence` does not exist.

**Step 3: Implement the minimal pure contract**

Add:

```rust
pub const PROTOCOL: &str = "microstructure_evidence.v1";

pub struct EvidenceClockV1 {
    pub exchange_event_at_ms: Option<i64>,
    pub received_at_ms: i64,
    pub durable_at_ms: i64,
    pub available_at_ms: i64,
}

pub enum EvidenceAvailabilityV1 {
    Available,
    Unavailable { reason: String },
}

pub struct EvidenceComponentV1<T> {
    pub availability: EvidenceAvailabilityV1,
    pub source_identity: String,
    pub quality_epoch: u64,
    pub clock: EvidenceClockV1,
    pub facts: Option<T>,
}

pub struct TradeHorizonFactsV1 {
    pub horizon_seconds: u16,
    pub trade_count: u64,
    pub quote_notional: f64,
    pub signed_notional_ratio: f64,
    pub displacement_bps: f64,
    pub path_length_bps: f64,
    pub path_efficiency: f64,
}

pub struct TradeImpulseFactsV1 { pub horizons: Vec<TradeHorizonFactsV1> }
pub struct ContinuousDepthFactsV1 { /* radius, bid/ask notional, imbalance, deltas */ }
pub struct WallSideLifecycleFactsV1 { /* sampled coverage, executed/cancelled/refilled ratios */ }
pub struct WallLifecycleFactsV1 { /* provenance plus bid/ask sides */ }
pub struct RegimeContextFactsV1 { /* closed-candle and multi-minute factual summaries */ }

pub struct MicrostructureEvidenceV1 {
    pub protocol: String,
    pub identity_sha256: String,
    pub symbol: String,
    pub as_of_ms: i64,
    pub trade: EvidenceComponentV1<TradeImpulseFactsV1>,
    pub depth: EvidenceComponentV1<ContinuousDepthFactsV1>,
    pub wall: EvidenceComponentV1<WallLifecycleFactsV1>,
    pub regime: EvidenceComponentV1<RegimeContextFactsV1>,
}
```

Implement `validate`, `unsigned_identity`, and `seal_identity`. Hash canonical serialized bytes with the identity field cleared. Require `received_at_ms <= durable_at_ms <= available_at_ms <= as_of_ms`; do not compare exchange time with the local clock. Require exact sorted unique horizons and finite bounded ratios. An unavailable component has `facts == None`; an available component has `facts != None`.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-core --test microstructure_evidence_contract
```

Expected: all contract tests pass.

**Step 5: Commit**

```bash
git add crates/trading-core/src/lib.rs crates/trading-core/src/microstructure_evidence.rs crates/trading-core/tests/microstructure_evidence_contract.rs
git commit -m "feat: add immutable microstructure evidence contract"
```

### Task 2: Add the research assembler without file I/O

**Files:**
- Create: `crates/trading-research/src/microstructure_evidence.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Create: `crates/trading-research/tests/microstructure_evidence_assembly.rs`

**Step 1: Write failing assembler tests**

Use real existing types from `rolling_entry::dataset`, `adaptive_near_depth`, and `wall_process_collection`. Cover:

```rust
#[test]
fn assembler_maps_multiscale_trade_fields_without_reordering() {}

#[test]
fn missing_depth_is_typed_unavailable_not_zero_depth() {}

#[test]
fn sampled_same_wall_process_preserves_sampled_provenance() {}

#[test]
fn quality_epoch_boundary_rejects_cross_lineage_wall_inference() {}

#[test]
fn fixed_and_rolling_targets_share_target_neutral_evidence_identity() {}
```

The final test varies only target/settlement metadata outside the assembly input and expects identical serialized evidence.

**Step 2: Run and verify RED**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_assembly
```

Expected: compilation fails because the assembler is absent.

**Step 3: Implement the minimal assembler**

Create an explicit input type rather than reading ambient globals:

```rust
pub struct EvidenceAssemblyInputV1<'a> {
    pub symbol: &'a str,
    pub as_of_ms: i64,
    pub trade_source: SourceEvidenceInput<'a>,
    pub timeline_feature_names: &'a [String],
    pub timeline_features: &'a [f64],
    pub depth_source: Option<SourceEvidenceInput<'a>>,
    pub depth_feature_names: &'a [String],
    pub depth_features: Option<&'a [f64]>,
    pub wall_source: Option<SourceEvidenceInput<'a>>,
    pub wall_process: Option<&'a ProcessFeatures>,
    pub regime_source: SourceEvidenceInput<'a>,
    pub candle_feature_names: &'a [String],
    pub candle_features: &'a [f64],
}
```

Map by exact feature name and reject duplicates, missing required fields, non-finite values, mismatched widths, future availability, and cross-epoch wall evidence. Do not infer an institution, iceberg, direction, or probability.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_assembly
```

Expected: all assembler tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/lib.rs crates/trading-research/src/microstructure_evidence.rs crates/trading-research/tests/microstructure_evidence_assembly.rs
git commit -m "feat: assemble canonical microstructure evidence"
```

### Task 3: Add a descriptive state that cannot change probability

**Files:**
- Create: `crates/trading-research/src/descriptive_market_state.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Create: `crates/trading-research/tests/descriptive_market_state.rs`

**Step 1: Write failing state tests**

Cover golden fixtures:

```rust
#[test]
fn aligned_pressure_and_improving_response_is_directional_pressure() {}

#[test]
fn persistent_pressure_with_relative_response_decay_is_decay() {}

#[test]
fn absorption_requires_execution_attribution_and_refill_evidence() {}

#[test]
fn a_health_epoch_change_alone_cannot_change_the_market_label() {}

#[test]
fn contradictory_horizons_are_conflicted_not_directional() {}

#[test]
fn state_has_no_probability_or_order_action_field() {}
```

Use direction-normalized comparisons and within-snapshot relative ranks. Do not introduce an absolute trading threshold in these tests.

**Step 2: Run and verify RED**

Run:

```bash
cargo test -p trading-research --test descriptive_market_state
```

Expected: compilation fails because the state projection is absent.

**Step 3: Implement the minimal descriptive projection**

Add:

```rust
pub enum DescriptiveLabelV1 {
    DirectionalPressureWithResponse,
    PressureWithResponseDecay,
    OpposingAbsorptionEvidence,
    LiquidityWithdrawal,
    ConflictedOrDisordered,
    InsufficientEvidence,
}

pub struct DescriptiveMarketStateV1 {
    pub protocol: String,
    pub evidence_identity_sha256: String,
    pub label: DescriptiveLabelV1,
    pub direction: Option<MarketDirection>,
    pub supporting_fact_ids: Vec<String>,
    pub contradicting_fact_ids: Vec<String>,
    pub available_components: u8,
    pub required_components: u8,
}
```

Require pressure agreement across multiple horizons before assigning direction. Compare short response with longer response to describe improvement or decay. Require attributed execution plus refill on the opposing wall before describing absorption. Health fields only affect completeness, not a label when the same market facts remain available.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-research --test descriptive_market_state
```

Expected: all state tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/lib.rs crates/trading-research/src/descriptive_market_state.rs crates/trading-research/tests/descriptive_market_state.rs
git commit -m "feat: derive descriptive market state from evidence"
```

### Task 4: Build deterministic offline replay and coverage audit

**Files:**
- Create: `crates/trading-research/src/bin/microstructure_evidence_replay.rs`
- Create: `crates/trading-research/tests/microstructure_evidence_replay.rs`
- Create: `scripts/audit_microstructure_evidence.mjs`

**Step 1: Write failing replay tests**

Create a temporary fixture containing existing rolling-entry rows, continuous-depth rows, and sampled wall process rows. Assert:

- one immutable `evidence.json` and `state.json` per accepted as-of point;
- stable rejection rows for missing or cross-generation evidence;
- byte-identical output across two runs;
- report prevalence and missingness sum to the total cohort;
- no model probability file is created or modified.

**Step 2: Run and verify RED**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_replay
```

Expected: failure because the replay binary does not exist.

**Step 3: Implement replay and audit**

The binary accepts only explicit paths:

```text
--rolling-rows <path>
--continuous-depth <path>
--wall-process <path>
--output-dir <new-empty-path>
```

It writes `manifest.json`, `evidence.jsonl`, `states.jsonl`, `rejections.jsonl`, and `report.json` atomically. The report includes component availability, radius distribution, wall evidence coverage, state prevalence, contradiction prevalence, and source hashes. It states `future_oos=false`, `actionable=false`, and `probability_changed=false`.

The JavaScript audit verifies hashes, identities, count conservation, sorted unique as-of identities, absence of future availability, and the no-probability-change declaration.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_replay
```

Expected: all replay tests pass.

**Step 5: Run the audit on a new output directory**

Run the replay against a small existing immutable cohort, then:

```bash
node scripts/audit_microstructure_evidence.mjs <output-dir>
```

Expected: `PASS`, with explicit availability and prevalence counts.

**Step 6: Commit**

```bash
git add crates/trading-research/src/bin/microstructure_evidence_replay.rs crates/trading-research/tests/microstructure_evidence_replay.rs scripts/audit_microstructure_evidence.mjs
git commit -m "feat: replay and audit market evidence states"
```

### Task 5: Add an additive live sidecar with immutable persistence

**Files:**
- Create: `crates/trading-research/src/microstructure_evidence_live.rs`
- Create: `crates/trading-research/src/bin/microstructure_evidence_live.rs`
- Create: `crates/trading-research/tests/microstructure_evidence_live.rs`

**Step 1: Write failing live-sidecar tests**

Test that the sidecar:

- reads only persisted upstream reports/artifacts;
- never exposes a snapshot before durable write succeeds;
- emits once per new as-of identity;
- preserves source-health failures as availability reasons;
- never modifies model output, thresholds, prediction counts, or settlement files;
- resumes idempotently and rejects identity conflicts.

**Step 2: Run and verify RED**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_live
```

Expected: failure because the live sidecar is absent.

**Step 3: Implement the minimal sidecar**

Persist under a new output root with its own lock and identity. Use temporary-file plus atomic rename for snapshots and state. Do not start, stop, or own existing collectors. Shutdown flushes only its own writes.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_live
```

Expected: all sidecar tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/microstructure_evidence_live.rs crates/trading-research/src/bin/microstructure_evidence_live.rs crates/trading-research/tests/microstructure_evidence_live.rs
git commit -m "feat: persist live market evidence sidecar"
```

### Task 6: Render the four concerns separately

**Files:**
- Create: `crates/trading-research/src/microstructure_evidence_display.rs`
- Create: `crates/trading-research/tests/microstructure_evidence_display.rs`
- Modify only after parity: the selected operator CLI entrypoint identified by the live-sidecar integration test

**Step 1: Write failing display snapshot tests**

Assert exactly four semantic lines: evidence, descriptive state, unchanged model, lifecycle. Verify:

- source health is never rendered as a market label;
- a model route is never rendered as evidence;
- sampled/missing walls cannot be described as confirmed absorption;
- unavailable is not rendered as zero;
- unchanged heartbeat remains single-frame and does not scroll;
- model probability bytes are the existing persisted values.

**Step 2: Run and verify RED**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_display
```

Expected: failure because the renderer is absent.

**Step 3: Implement the renderer and additive attachment**

The renderer consumes only persisted `MicrostructureEvidenceV1`, `DescriptiveMarketStateV1`, existing model output, and existing lifecycle output. It performs no thresholds or probability arithmetic.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test -p trading-research --test microstructure_evidence_display
```

Expected: all display tests pass.

**Step 5: Commit**

```bash
git add crates/trading-research/src/microstructure_evidence_display.rs crates/trading-research/tests/microstructure_evidence_display.rs <selected-cli-file>
git commit -m "feat: display separated market evidence state"
```

### Task 7: Verify no behavioral regression

**Files:**
- Modify only if a test exposes a defect in the new code; do not relax existing gates.

**Step 1: Run focused suites**

```bash
cargo test -p trading-core --test microstructure_evidence_contract
cargo test -p trading-research --test microstructure_evidence_assembly
cargo test -p trading-research --test descriptive_market_state
cargo test -p trading-research --test microstructure_evidence_replay
cargo test -p trading-research --test microstructure_evidence_live
cargo test -p trading-research --test microstructure_evidence_display
```

Expected: all pass.

**Step 2: Verify affected crates**

```bash
cargo test -p trading-core
cargo test -p trading-research
cargo check --workspace --all-targets
```

Expected: all pass, or every unrelated pre-existing failure is recorded with evidence and left untouched.

**Step 3: Compare frozen behavior**

Run the existing model golden tests and compare a before/after fixture:

- identical probability bytes;
- identical model artifact hash;
- identical prediction/settlement admission;
- additional evidence files only.

**Step 4: Run offline replay twice**

Expected: evidence and state outputs have identical SHA-256 hashes across runs.

**Step 5: Perform a short isolated live observation**

Start only the additive sidecar against a healthy existing collector. Verify snapshot freshness, no upstream ownership changes, one Ctrl-C shutdown, and no model/sample mutation. Do not promote or trade.

**Step 6: Commit verification evidence**

```bash
git add artifacts/verification/<new-evidence-verification-report>
git commit -m "test: verify market evidence state isolation"
```
