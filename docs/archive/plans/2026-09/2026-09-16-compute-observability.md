# Scientific Compute Observability Foundation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a reusable AOP-style compute observation contract and validate it on Liquidity engine snapshot and Wall V2 snapshot calculations without changing numerical or wire behavior.

**Architecture:** `trading-infra` owns a typed `ComputeObserver` and task-scoped `ComputeGuard`; runtime and research layers only project domain facts into compact input/output metadata. `trading-runtime` wraps existing Liquidity calculations at orchestration boundaries, leaving pure calculators and public snapshots unchanged.

**Tech Stack:** Rust 2024, Tokio, `tracing`, serde JSON, existing `observability_event.v1` JSONL writer and architecture tests.

---

### Task 1: Define the deterministic compute lifecycle contract

**Files:**
- Create: `crates/trading-infra/src/observability/compute.rs`
- Modify: `crates/trading-infra/src/observability.rs`
- Test: `crates/trading-infra/src/observability/compute.rs`

**Step 1: Write failing lifecycle tests**

Add tests for a pure state object using explicit monotonic timestamps:

```rust
#[test]
fn complete_records_latency_and_cannot_emit_a_second_terminal_outcome() {
    let mut state = ComputeLifecycleState::new(1_000);
    let completed = state.complete(1_037).unwrap();
    assert_eq!(completed.latency_ms, 37);
    assert!(state.reject(1_040).is_none());
}

#[test]
fn unfinished_operation_becomes_cancelled() {
    let mut state = ComputeLifecycleState::new(2_000);
    let cancelled = state.cancel(2_015).unwrap();
    assert_eq!(cancelled.status, ComputeStatus::Cancelled);
}
```

Also cover rejected, failed, negative/saturated clock deltas, and exactly-one-terminal semantics.

**Step 2: Run the focused test and verify RED**

Run:

```bash
cargo test -p trading-infra compute_observability -- --nocapture
```

Expected: FAIL because the compute module and lifecycle types do not exist.

**Step 3: Implement the pure lifecycle types**

Implement:

```rust
pub enum ComputeStatus { Completed, Rejected, Failed, Cancelled }

pub struct ComputeTerminal {
    pub status: ComputeStatus,
    pub latency_ms: u64,
}

struct ComputeLifecycleState {
    started_ms: u64,
    terminal: bool,
}
```

Every terminal method returns `None` after the first successful transition. Use saturating subtraction for clock safety.

**Step 4: Run the test and verify GREEN**

Run the focused command again. Expected: all compute lifecycle tests PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/observability.rs crates/trading-infra/src/observability/compute.rs
git commit -m "feat: define typed compute observation lifecycle"
```

### Task 2: Add the reusable ComputeObserver and guard

**Files:**
- Modify: `crates/trading-infra/src/observability/compute.rs`
- Modify: `crates/trading-infra/src/observability.rs`
- Test: `crates/trading-infra/tests/observability_protocol.rs`

**Step 1: Write failing protocol and guard tests**

Add tests that initialize local observability, begin an operation, and verify:

```rust
let operation = observer.begin(
    ComputeOperation::new("liquidity.snapshot")
        .with_symbol("BTCUSDT")
        .with_window_id("window-1")
        .with_input(ComputeInput::fresh("depth", 12)),
);
operation.complete(
    ComputeOutput::new("liquidity_api_snapshot.v1")
        .with_event_id("snapshot-1")
        .with_quality("execution_grade", true),
);
```

Assert stable `compute.started` and `compute.completed` codes, common `operation_id`, phase, latency, input health, output protocol, and correlation fields. Add separate tests for rejected, failed, and dropped guard cancellation. Assert one terminal event and secret redaction.

**Step 2: Run and verify RED**

```bash
cargo test -p trading-infra --test observability_protocol compute_guard -- --nocapture
```

Expected: FAIL because `ComputeObserver`, builders, and guard do not exist.

**Step 3: Implement metadata builders**

Add bounded typed metadata:

```rust
pub struct ComputeInput {
    pub source: String,
    pub age_ms: Option<u64>,
    pub complete: bool,
    pub quality: Option<String>,
    pub sequence_id: Option<String>,
}

pub struct ComputeOutput {
    pub protocol: String,
    pub event_id: Option<String>,
    pub quality: BTreeMap<String, Value>,
}
```

`ComputeOperation` carries phase plus optional symbol/window/event/dataset/model/protocol/build fields and a bounded input list. Do not accept arbitrary payload maps for inputs.

**Step 4: Implement observer and RAII guard**

`ComputeObserver::new(identity, module, version)` creates a `Calculator` module context and emits registered, started, and healthy. `begin` emits DEBUG `compute.started` and returns `ComputeGuard`. Terminal methods consume the guard and emit completed/rejected/failed. `Drop` emits cancelled only when no terminal method ran.

Use an internal clock trait with a production monotonic clock and deterministic test clock. Observation failures must not affect the wrapped calculation.

**Step 5: Run protocol tests and verify GREEN**

```bash
cargo test -p trading-infra compute_observability -- --nocapture
cargo test -p trading-infra --test observability_protocol compute_guard -- --nocapture
```

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-infra/src/observability.rs crates/trading-infra/src/observability/compute.rs crates/trading-infra/tests/observability_protocol.rs
git commit -m "feat: add reusable compute observation aspect"
```

### Task 3: Build a Liquidity metadata adapter

**Files:**
- Create: `crates/trading-runtime/src/liquidity_compute_observability.rs`
- Modify: `crates/trading-runtime/src/lib.rs`
- Test: `crates/trading-runtime/src/liquidity_compute_observability.rs`

**Step 1: Write failing adapter tests**

Create representative `LiquidityEngineSnapshot` and `LiquidityApiSnapshotV2` fixtures. Assert that projection produces only:

- feed ages and availability;
- sequence continuity/identity;
- execution-grade or warmed-up quality;
- output event/protocol identity.

Assert that serialized metadata does not contain price, quantity, depth levels, walls, vacuum regions, trades, feature vectors, or model outputs.

**Step 2: Run and verify RED**

```bash
cargo test -p trading-runtime liquidity_compute_observability -- --nocapture
```

Expected: FAIL because the adapter does not exist.

**Step 3: Implement the minimal adapter**

Implement `LiquidityComputeObservers` with two `ComputeObserver` instances and pure projection helpers:

```rust
pub fn engine_snapshot_operation(symbol: &str, state: &LiquidityEngineState) -> ComputeOperation;
pub fn engine_snapshot_output(snapshot: &LiquidityEngineSnapshot) -> ComputeOutput;
pub fn wall_snapshot_operation(symbol: &str, now_ms: i64, state: &LiquidityEngineState) -> ComputeOperation;
pub fn wall_snapshot_output(snapshot: &LiquidityApiSnapshotV2) -> ComputeOutput;
```

Do not import the adapter into pure calculator files.

**Step 4: Run focused tests and verify GREEN**

Run the focused test again. Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/lib.rs crates/trading-runtime/src/liquidity_compute_observability.rs
git commit -m "feat: project Liquidity compute observation metadata"
```

### Task 4: Weave the aspect around Liquidity calculations

**Files:**
- Modify: `crates/trading-runtime/src/liquidity_driver.rs`
- Modify: `crates/trading-runtime/src/liquidity_driver_policy.rs`
- Test: `crates/trading-runtime/src/liquidity_driver_policy.rs`
- Test: `tests/architecture_boundaries.rs`

**Step 1: Write failing wiring and compatibility tests**

Add an architecture test requiring all engine snapshot construction in `liquidity_driver.rs` to pass through one observed wrapper and requiring Wall V2 snapshot construction to use the same foundation. Freeze existing snapshot/event serialization in focused compatibility tests.

**Step 2: Run and verify RED**

```bash
cargo test --test architecture_boundaries liquidity_compute_observability -- --nocapture
```

Expected: FAIL because direct calls to `build_engine_snapshot_with_policy` and `wall_v2_api_snapshot` still bypass the aspect.

**Step 3: Add central observed wrappers**

Introduce:

```rust
fn compute_engine_snapshot(
    observers: &LiquidityComputeObservers,
    policy: &LiquiditySnapshotPolicy,
    refresh_ms: u64,
    state: &mut LiquidityEngineState,
) -> LiquidityEngineSnapshot;
```

It begins observation, calls the existing pure builder exactly once, completes with projected output, and returns the unchanged snapshot. Replace every direct driver call with this wrapper.

Wrap `wall_v2_api_snapshot` inside `emit_wall_v2_snapshot` using the Wall V2 observer. Treat `warmed_up=false` as completed with quality metadata, not rejected.

**Step 4: Remove duplicate ad-hoc compute emission**

Move the existing `feature.compute.completed` debug event in `emit_engine_snapshot` into the typed aspect. Preserve the source event ID and all downstream watch/broadcast behavior. Leave HTTP delivery tracing classified as transport delivery.

**Step 5: Run focused tests and verify GREEN**

```bash
cargo test -p trading-runtime liquidity_driver_policy -- --nocapture
cargo test -p trading-runtime liquidity_compute_observability -- --nocapture
cargo test --test architecture_boundaries liquidity_compute_observability -- --nocapture
```

Expected: PASS with byte-compatible API snapshots and event projections.

**Step 6: Commit**

```bash
git add crates/trading-runtime/src/liquidity_driver.rs crates/trading-runtime/src/liquidity_driver_policy.rs tests/architecture_boundaries.rs
git commit -m "feat: observe Liquidity scientific computations"
```

### Task 5: Verify end-to-end reconstruction and non-interference

**Files:**
- Create: `crates/trading-runtime/tests/liquidity_compute_observability.rs`
- Modify: `crates/trading-infra/src/observability/compute.rs` only if the test exposes a contract defect
- Modify: `crates/trading-runtime/src/liquidity_compute_observability.rs` only if the test exposes an adapter defect

**Step 1: Add an end-to-end JSONL test**

Initialize observability in a temporary directory, run one engine snapshot and one Wall V2 snapshot through the wrappers, then read JSONL. Verify ordered phase events, operation IDs, latency fields, session/run/symbol correlation, input ages, output identities, and absence of raw market payloads.

Add a generic rejected operation and verify its reason is queryable without marking a valid low-quality snapshot rejected.

**Step 2: Run and verify RED if a contract gap exists**

```bash
cargo test -p trading-runtime --test liquidity_compute_observability -- --nocapture
```

Expected: FAIL until every required field is persisted and queryable.

**Step 3: Make the smallest correction required**

Do not change calculation results, reconnect policies, freshness thresholds, quality gates, API schemas, storage paths, or research artifacts.

**Step 4: Run focused verification**

```bash
cargo test -p trading-runtime --test liquidity_compute_observability -- --nocapture
cargo test -p trading-infra --test observability_protocol -- --nocapture
cargo test --test architecture_boundaries liquidity_compute_observability -- --nocapture
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-runtime/tests/liquidity_compute_observability.rs crates/trading-infra/src/observability/compute.rs crates/trading-runtime/src/liquidity_compute_observability.rs
git commit -m "test: verify Liquidity compute observation chain"
```

### Task 6: Complete compatibility and workspace verification

**Files:**
- Modify: `docs/plans/2026-09-16-compute-observability-design.md` only if implementation evidence requires clarification

**Step 1: Run formatting and compilation**

```bash
cargo fmt --all -- --check
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo check --workspace --all-targets
```

Expected: both commands exit 0 with no warnings introduced by this batch.

**Step 2: Run affected suites**

```bash
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test -p trading-infra --test observability_protocol
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test -p trading-runtime liquidity_compute_observability
CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test --test architecture_boundaries
```

Expected: PASS.

**Step 3: Run the complete workspace suite**

Because existing launcher tests contend on a fixed loopback endpoint under parallel scheduling, use complete serial test scheduling without skipping tests:

```bash
RUST_TEST_THREADS=1 CARGO_TARGET_DIR=/Users/dongqing/trading_system/target cargo test --workspace
```

Expected: exit 0. Record the known long archive test duration separately from feature performance.

**Step 4: Inspect the final change boundary**

```bash
git status --short
git diff --check
git diff --stat main...HEAD
```

Confirm no market data, research datasets, model artifacts, generated logs, API schemas, or calculation formulas changed.

**Step 5: Commit any evidence-only documentation correction**

```bash
git add docs/plans/2026-09-16-compute-observability-design.md
git commit -m "docs: finalize compute observability rollout evidence"
```
