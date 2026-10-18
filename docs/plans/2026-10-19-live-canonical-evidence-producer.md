# Live Canonical Evidence Producer Implementation Plan

> **For Codex:** implement task-by-task with test-driven development and fresh verification. Do not restart collectors, rewrite old samples, or promote a model while executing this plan.

**Goal:** Produce causal live `MicrostructureEvidenceV1` snapshots from exact 5/15/30/60/120/180-second trade facts, 20 closed one-minute candles, continuous depth, and sampled same-wall evidence, then expose the persisted evidence/state through the compact operator CLI without changing model probability.

**Architecture:** Reuse the rolling-entry feature formulas as the single historical/live implementation. Add a gap-aware 20-minute accumulator owned by the continuous collection process, publish immutable evidence into the existing live sidecar inbox, and render only persisted evidence/state/model/lifecycle records. Startup never backfills: regime evidence remains typed unavailable until 20 continuous live minutes exist.

**Tech Stack:** Rust 2024, serde/serde_json, existing `trading-core` evidence contract, existing `trading-research` rolling-entry/depth/wall collectors, durable atomic JSON helpers, Cargo tests, Python launcher tests.

---

## Task 1: Make the historical feature formulas reusable without changing them

**Files:**
- Modify: `crates/trading-research/src/rolling_entry/dataset.rs`
- Create: `crates/trading-research/tests/rolling_entry_causal_features.rs`

### Step 1: Write failing parity tests

Add deterministic trade fixtures and assert:

```rust
#[test]
fn public_timeline_projection_matches_frozen_historical_row() {}

#[test]
fn public_candle_projection_matches_frozen_historical_row() {}

#[test]
fn open_decision_minute_is_excluded_from_closed_candles() {}
```

The test compares the new public causal projection directly with `build_row`; it must not reimplement formulas in the test.

### Step 2: Run RED

```bash
cargo test -p trading-research --test rolling_entry_causal_features
```

Expected: compilation fails because public causal projection functions do not exist.

### Step 3: Expose the existing pure projections

Expose small public wrappers around the existing `timeline_features` and `candle_features` implementations. Keep constants, feature ordering, inclusivity, units, and error names unchanged. Do not copy the formulas into a live-only module.

### Step 4: Run GREEN

```bash
cargo test -p trading-research --test rolling_entry_causal_features
cargo test -p trading-research --test rolling_entry_dataset
```

Expected: parity and existing historical tests pass.

## Task 2: Allow typed regime unavailability in canonical assembly

**Files:**
- Modify: `crates/trading-research/src/microstructure_evidence.rs`
- Modify: `crates/trading-research/src/bin/microstructure_evidence_replay.rs`
- Modify: `crates/trading-research/tests/microstructure_evidence_assembly.rs`

### Step 1: Write failing availability tests

Cover:

```rust
#[test]
fn insufficient_twenty_minute_history_is_typed_unavailable() {}

#[test]
fn regime_features_and_rejection_are_mutually_exclusive() {}

#[test]
fn unavailable_regime_never_contains_zero_facts() {}
```

### Step 2: Run RED

```bash
cargo test -p trading-research --test microstructure_evidence_assembly
```

Expected: the current input contract requires an unconditional candle vector.

### Step 3: Implement minimal optional regime input

Change the assembly input to accept either `candle_features` or `regime_rejection`, never both or neither. Build an unavailable regime component with the stable reason `INSUFFICIENT_20M_HISTORY` during warm-up. Keep trade and response facts available when their own history is valid. Update replay construction without changing fully available replay output.

### Step 4: Run GREEN

```bash
cargo test -p trading-research --test microstructure_evidence_assembly
cargo test -p trading-research --test microstructure_evidence_replay
```

Expected: old available snapshots remain byte-stable; new unavailable-regime fixtures pass.

## Task 3: Add the gap-aware live 20-minute accumulator

**Files:**
- Create: `crates/trading-research/src/live_canonical_evidence.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Create: `crates/trading-research/tests/live_canonical_evidence_history.rs`

### Step 1: Write failing causal-history tests

Cover one invariant per test:

```rust
#[test]
fn warmup_requires_twenty_continuous_minutes_not_process_age() {}

#[test]
fn duplicate_poll_rows_are_deduplicated_by_trade_identity() {}

#[test]
fn aggregate_trade_gap_resets_the_lineage_and_warmup() {}

#[test]
fn source_run_or_ingestion_epoch_change_resets_the_lineage() {}

#[test]
fn future_available_trade_is_never_selected() {}

#[test]
fn live_projection_matches_historical_projection_for_same_tape() {}
```

### Step 2: Run RED

```bash
cargo test -p trading-research --test live_canonical_evidence_history
```

Expected: module and accumulator are absent.

### Step 3: Implement the bounded accumulator

Add a research-only accumulator that:

- consumes `PathStructureLiquidityFacts` already fetched by the existing loop;
- stores chronological `TradeReference` rows keyed by aggregate trade ID;
- deduplicates overlapping 15-second HTTP snapshots;
- verifies ID order, transport health, gap counters, connected generation, source run, and local availability;
- retains 20 minutes plus a bounded safety margin;
- exposes exact timeline facts immediately when valid;
- exposes candle/regime facts only after 20 continuous minutes;
- resets on any unbridgeable boundary and returns a stable typed reason.

No REST call, Raw Tape replay, background thread, model call, or probability calculation belongs in this type.

### Step 4: Run GREEN

```bash
cargo test -p trading-research --test live_canonical_evidence_history
```

Expected: all causal-history tests pass.

## Task 4: Publish canonical evidence from the continuous collector

**Files:**
- Modify: `crates/trading-research/src/live_canonical_evidence.rs`
- Modify: `crates/trading-research/src/continuous_depth_collection.rs`
- Modify: `crates/trading-research/src/wall_process_collection.rs`
- Modify: `crates/trading-research/src/bin/fixed_joint_probability_oos.rs`
- Create: `crates/trading-research/tests/live_canonical_evidence_publication.rs`

### Step 1: Write failing publication tests

Cover:

```rust
#[test]
fn warmup_window_publishes_typed_regime_unavailability() {}

#[test]
fn ready_window_publishes_exact_trade_regime_depth_and_wall_facts() {}

#[test]
fn missing_depth_or_wall_is_typed_unavailable_not_zero_filled() {}

#[test]
fn cross_lineage_wall_evidence_is_rejected() {}

#[test]
fn repeated_publication_is_idempotent_and_conflicts_fail_closed() {}

#[test]
fn partial_json_is_never_visible_in_the_inbox() {}
```

### Step 2: Run RED

```bash
cargo test -p trading-research --test live_canonical_evidence_publication
```

Expected: producer/inbox integration does not exist.

### Step 3: Persist the minimum additional provenance

Expose the already-validated wall-process quality epoch as an additive optional `ProcessFeatures` field. Preserve compatibility with old samples through serde defaults. Do not upgrade sampled wall evidence to complete event history.

### Step 4: Wire the accumulator into collection mode

In `fixed_joint_probability_oos` collection mode:

- feed every successfully fetched liquidity fact batch to the accumulator before prediction pairing;
- notify the accumulator on source-fetch failure or committed trade gap;
- after `ContinuousCollection::record_context`, assemble the canonical snapshot from the frozen as-of trade/regime projection, sealed depth record, and compatible sampled wall record;
- publish `<as_of_ms>.json` atomically under a new `canonical_evidence_inbox` directory;
- preserve immutable conflicts and durability errors as hard failures for the new path;
- never mutate `Prediction`, old contexts, or old samples.

Add producer warm-up/continuity counters to the collection report without changing existing counters.

### Step 5: Run GREEN

```bash
cargo test -p trading-research --test live_canonical_evidence_publication
cargo test -p trading-research --test continuous_depth_collection
```

Expected: evidence publication, idempotence, and existing collection tests pass.

## Task 5: Verify the existing sidecar consumes the live inbox unchanged

**Files:**
- Modify: `crates/trading-research/tests/microstructure_evidence_live.rs`
- Create: `crates/trading-research/tests/live_canonical_evidence_sidecar.rs`

### Step 1: Write the end-to-end failing test

Generate one warm-up snapshot and one ready snapshot through the live producer, scan them using `LiveEvidenceSidecar`, and assert:

- evidence identity is preserved;
- state references the exact evidence identity;
- warm-up state remains insufficient evidence;
- ready state is derived from facts, not source health;
- replaying the same inbox emits nothing new.

### Step 2: Run RED, implement only necessary adapter fixes, and run GREEN

```bash
cargo test -p trading-research --test live_canonical_evidence_sidecar
cargo test -p trading-research --test microstructure_evidence_live
```

Do not add a second sidecar protocol if the current one already accepts the producer output.

## Task 6: Attach persisted evidence/state to the compact operator CLI

**Files:**
- Modify: `crates/trading-research/src/continuous_trade_gate/live/cli.rs`
- Modify: `crates/trading-research/src/continuous_trade_gate/live/recorder.rs`
- Modify: `scripts/lib/continuous_state_launcher.py`
- Modify: `scripts/tests/test_continuous_state_launcher.py`
- Create: `crates/trading-research/tests/continuous_state_evidence_display.rs`

### Step 1: Write failing CLI tests

Cover:

```rust
#[test]
fn cli_renders_four_lines_from_persisted_records_only() {}

#[test]
fn warmup_reason_is_explicit_and_not_rendered_as_neutral_market_state() {}

#[test]
fn missing_sidecar_never_changes_model_probability_or_route() {}

#[test]
fn cli_does_not_recompute_probability_threshold_or_evidence_label() {}
```

The launcher test must prove it passes canonical inbox/sidecar paths without starting a duplicate market source.

### Step 2: Run RED

```bash
cargo test -p trading-research --test continuous_state_evidence_display
python3 -m unittest scripts.tests.test_continuous_state_launcher
```

Expected: current CLI cannot join canonical evidence/state records.

### Step 3: Implement read-only joining and rendering

Read the latest compatible persisted evidence/state plus the existing persisted model and lifecycle record. Join by symbol/as-of/model event identity, then call the canonical four-line renderer. If no compatible evidence exists, render the stable blocker; do not synthesize facts or change the existing model result.

### Step 4: Run GREEN

```bash
cargo test -p trading-research --test continuous_state_evidence_display
python3 -m unittest scripts.tests.test_continuous_state_launcher
```

Expected: concise output and launcher ownership tests pass.

## Task 7: Full verification without live restart

Run:

```bash
cargo test -p trading-core --test microstructure_evidence_contract
cargo test -p trading-research --test rolling_entry_causal_features
cargo test -p trading-research --test microstructure_evidence_assembly
cargo test -p trading-research --test live_canonical_evidence_history
cargo test -p trading-research --test live_canonical_evidence_publication
cargo test -p trading-research --test live_canonical_evidence_sidecar
cargo test -p trading-research --test continuous_state_evidence_display
cargo test -p trading-research
cargo check --workspace --all-targets
python3 -m unittest scripts.tests.test_continuous_state_launcher
```

Then run an offline fixture smoke test through:

```text
live accumulator -> canonical inbox -> existing sidecar -> four-line renderer
```

Acceptance:

- historical/live feature parity is exact;
- 20-minute warm-up cannot be bypassed;
- source gaps reset warm-up;
- model artifact hashes and old prediction probabilities are unchanged;
- no current collector is restarted;
- no existing sample or output directory is rewritten;
- the new path remains `RESEARCH ONLY · NO TRADE`.

Only after these checks may a separate operator-approved step launch the new path against live data.

