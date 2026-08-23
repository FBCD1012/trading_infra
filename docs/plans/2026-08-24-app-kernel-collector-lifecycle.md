# App Kernel Collector Lifecycle Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace duplicated Settlement Kernel task construction and CSV delivery lifecycles in six App research collectors with one runtime-owned shared skeleton while preserving every external schema and prediction result.

**Architecture:** Add a small `app::kernel_collector` module that owns versioned task construction and typed, idempotent CSV result delivery. Domain settlement modules continue to own payload validation, probability/outcome mathematics, result schemas, CSV headers, row formatting, and notifications. Migrate two representative collectors first, enforce a first-batch LOC gate, then migrate the remaining four adapters.

**Tech Stack:** Rust, Serde/serde_json, anyhow, existing `trading_infra::settlement` kernel APIs, existing managed CSV storage, Cargo integration and architecture tests.

---

### Task 1: Freeze first-batch protocol and byte-output baselines

**Files:**
- Modify: `crates/trading-runtime/src/app/ten_minute_pricing.rs`
- Modify: `crates/trading-runtime/src/app/cross_market_probability.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Add failing golden assertions**

Extend the existing collector/adapter tests so a fixed Ten-minute payload and a fixed Cross-market payload assert:

- exact `SettlementId` string;
- exact target timestamp and maximum lag;
- exact adapter and payload versions;
- exact serialized task payload JSON;
- exact resolved CSV field vector;
- exact notification for Cross-market;
- second delivery reports `already_present=true` and does not append another row.

Add an architecture assertion requiring the new shared module path:

```rust
assert!(workspace.join("crates/trading-runtime/src/app/kernel_collector.rs").is_file());
```

**Step 2: Run tests and confirm the architecture assertion fails**

Run:

```bash
cargo test --test architecture_boundaries app_kernel_collector
cargo test -p trading-runtime ten_minute_pricing
cargo test -p trading-runtime cross_market_probability
```

Expected: the new architecture assertion fails because `kernel_collector.rs` does not exist; existing golden behavior tests pass.

**Step 3: Record the first-batch LOC baseline**

Run:

```bash
wc -l \
  crates/trading-runtime/src/app/ten_minute_pricing.rs \
  crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs \
  crates/trading-runtime/src/app/cross_market_probability.rs \
  crates/trading-runtime/src/app/cross_market_probability_settlement.rs
```

Save the exact count in the milestone progress document without changing source behavior.

**Step 4: Commit the baselines**

```bash
git add crates/trading-runtime/src/app/ten_minute_pricing.rs \
  crates/trading-runtime/src/app/cross_market_probability.rs \
  tests/architecture_boundaries.rs docs/refactor/2026-08-17-milestones.md
git commit -m "test: freeze app kernel collector contracts"
```

### Task 2: Add the minimal shared Kernel collector skeleton

**Files:**
- Create: `crates/trading-runtime/src/app/kernel_collector.rs`
- Modify: `crates/trading-runtime/src/app/mod.rs`
- Modify: `crates/trading-runtime/src/app/settlement_support.rs`
- Test: `crates/trading-runtime/src/app/kernel_collector.rs`

**Step 1: Write failing unit tests for shared task construction**

Cover exact lane, external ID, idempotency key, protocol versions, target, max lag, price protocol and payload JSON. Also cover an invalid external ID and serialization failure path where applicable.

**Step 2: Add the task specification and builder**

Implement a non-serialized internal specification equivalent to:

```rust
pub(super) struct KernelTaskSpec {
    pub lane: SettlementLane,
    pub idempotency_prefix: &'static str,
    pub adapter_version: &'static str,
    pub payload_version: &'static str,
    pub price_protocol: &'static str,
    pub require_ohlc: bool,
}

pub(super) fn task_draft<T: Serialize>(
    spec: &KernelTaskSpec,
    external_id: &str,
    payload: &T,
    target_ts_ms: i64,
    max_lag_ms: i64,
) -> anyhow::Result<SettlementTaskDraft>;
```

The helper must delegate to the existing `SettlementTaskDraft::new`; it must not change validation or normalize dynamic values.

**Step 3: Write failing delivery tests**

Use a temporary CSV to prove that a fixed result appends once, returns the same notification as the domain result, and reports a duplicate on the second delivery.

**Step 4: Implement typed CSV delivery composition**

Build a small internal helper around the existing `CsvSettlementSink`. It may accept function pointers/closures for result key, row append and optional notification. It must not own domain result schemas or headers.

**Step 5: Run focused tests**

```bash
cargo test -p trading-runtime kernel_collector
cargo test --test architecture_boundaries app_kernel_collector
```

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/mod.rs \
  crates/trading-runtime/src/app/settlement_support.rs \
  tests/architecture_boundaries.rs
git commit -m "refactor: add shared app kernel collector skeleton"
```

### Task 3: Migrate Ten-minute Pricing

**Files:**
- Modify: `crates/trading-runtime/src/app/ten_minute_pricing.rs`
- Modify: `crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs`
- Modify: `crates/trading-runtime/src/app/kernel_collector.rs`

**Step 1: Add a failing equivalence test**

Construct the same `PendingTenMinutePricing` through the old golden fixture and shared builder. Assert exact task equality and exact resolved result JSON equality. Assert the legacy pending file remains byte-identical in Kernel mode.

**Step 2: Replace task construction with the shared builder**

Keep these constants and domain functions in `ten_minute_pricing_settlement.rs`:

- `ADAPTER_VERSION`, `PAYLOAD_VERSION`, `RESULT_VERSION`;
- `resolve_ten_minute_payload`;
- event payoff and MFE/MAE calculations;
- `MARKOUT_HEADER` and field formatting.

Move only generic draft construction and delivery orchestration to `kernel_collector`.

**Step 3: Replace the bespoke adapter shell**

Compose the shared typed CSV adapter with Ten-minute-specific resolver, key extraction and append function. Preserve the existing adapter contract and `DeliveryReceipt::silent` behavior exactly.

**Step 4: Run focused tests**

```bash
cargo test -p trading-runtime ten_minute_pricing
cargo test -p trading-runtime settlement_kernel
```

Expected: PASS with unchanged golden values.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/ten_minute_pricing.rs \
  crates/trading-runtime/src/app/ten_minute_pricing_settlement.rs
git commit -m "refactor: share ten minute pricing settlement lifecycle"
```

### Task 4: Migrate Cross-market Probability

**Files:**
- Modify: `crates/trading-runtime/src/app/cross_market_probability.rs`
- Modify: `crates/trading-runtime/src/app/cross_market_probability_settlement.rs`
- Modify: `crates/trading-runtime/src/app/kernel_collector.rs`
- Modify: `crates/trading-runtime/src/app/mod.rs`

**Step 1: Add a failing equivalence test**

Assert the shared builder produces exactly the frozen Cross-market task. Assert delivery preserves notification text and `CrossMarketProbabilityDomainEvent`; applying the same acknowledged result twice must update calibration histories once.

**Step 2: Replace task construction and adapter shell**

Use the shared task builder and typed CSV delivery. Preserve `resolve_cross_market_payload`, probability observations, timeliness cross-check, notification formatter and domain event schema in the domain module.

**Step 3: Keep acknowledged domain-event application explicit**

Do not move calibration history mutation into the generic skeleton. The App continues to decode the versioned domain event and call `apply_acknowledged_result`; only common acknowledgement routing/validation may be shared.

**Step 4: Run focused tests**

```bash
cargo test -p trading-runtime cross_market_probability
cargo test -p trading-runtime acknowledged_domain_event_updates_calibration_histories_once
cargo test -p trading-runtime settlement_kernel
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/cross_market_probability.rs \
  crates/trading-runtime/src/app/cross_market_probability_settlement.rs \
  crates/trading-runtime/src/app/mod.rs
git commit -m "refactor: share cross market settlement lifecycle"
```

### Task 5: Enforce the first-batch equivalence and LOC gate

**Files:**
- Modify: `docs/refactor/2026-08-17-milestones.md`

**Step 1: Run first-batch regression**

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test -p trading-runtime ten_minute_pricing
cargo test -p trading-runtime cross_market_probability
cargo test -p trading-runtime settlement_kernel
cargo test --test architecture_boundaries
```

Expected: all PASS.

**Step 2: Measure first-batch production LOC**

Repeat the Task 1 `wc -l` command, include `kernel_collector.rs`, and compare with the recorded baseline.

Expected: at least 800 net production lines removed. If this gate fails, stop and redesign before migrating the remaining collectors.

**Step 3: Record the checkpoint and commit**

```bash
git add docs/refactor/2026-08-17-milestones.md
git commit -m "docs: record app kernel collector phase one"
```

### Task 6: Migrate Poly Two-leg and Alpha Context

**Files:**
- Modify: `crates/trading-runtime/src/app/poly_two_leg_samples.rs`
- Modify: `crates/trading-runtime/src/app/poly_two_leg_settlement.rs`
- Modify: `crates/trading-runtime/src/app/alpha_context_samples.rs`
- Modify: `crates/trading-runtime/src/app/alpha_context_settlement.rs`
- Modify: `crates/trading-runtime/src/app/kernel_collector.rs`
- Test: `crates/trading-runtime/src/app/tests/poly_two_leg_samples.rs`

**Step 1: Freeze exact task/result fixtures**

Add golden assertions for every Poly Two-leg phase and for Alpha Context directional excursion fields. Include duplicate acknowledgement and legacy pending byte-preservation cases.

**Step 2: Migrate Poly Two-leg**

Share task construction and delivery only. Preserve event-cluster phase lookup, intermediate price, phase-specific payload and all multi-leg output logic.

**Step 3: Run Poly Two-leg tests and commit**

```bash
cargo test -p trading-runtime poly_two_leg
git add crates/trading-runtime/src/app/poly_two_leg_samples.rs \
  crates/trading-runtime/src/app/poly_two_leg_settlement.rs \
  crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/tests/poly_two_leg_samples.rs
git commit -m "refactor: share poly two leg settlement lifecycle"
```

**Step 4: Migrate Alpha Context**

Share task construction and delivery only. Preserve MFE/MAE excursion tracking, direction calculations, research sample references and dynamic configuration.

**Step 5: Run Alpha Context tests and commit**

```bash
cargo test -p trading-runtime alpha_context
git add crates/trading-runtime/src/app/alpha_context_samples.rs \
  crates/trading-runtime/src/app/alpha_context_settlement.rs \
  crates/trading-runtime/src/app/kernel_collector.rs
git commit -m "refactor: share alpha context settlement lifecycle"
```

### Task 7: Migrate Microstructure and Alpha Paper

**Files:**
- Modify: `crates/trading-runtime/src/app/microstructure_samples.rs`
- Modify: `crates/trading-runtime/src/app/microstructure_settlement.rs`
- Modify: `crates/trading-runtime/src/app/paper.rs`
- Modify: `crates/trading-runtime/src/app/paper_settlement.rs`
- Modify: `crates/trading-runtime/src/app/kernel_collector.rs`
- Modify: `crates/trading-runtime/src/app/mod.rs`
- Test: `crates/trading-runtime/src/app/tests/microstructure_samples.rs`
- Test: `crates/trading-runtime/src/app/tests/paper.rs`

**Step 1: Freeze exact Microstructure and Paper fixtures**

Assert payload JSON, task identity, timely/late handling, fill/payoff result fields, notification behavior and duplicate delivery.

**Step 2: Migrate Microstructure**

Keep state features, markout calculations and schema formatting local. Replace only common Kernel task and delivery plumbing.

**Step 3: Run focused tests and commit**

```bash
cargo test -p trading-runtime microstructure_samples
git add crates/trading-runtime/src/app/microstructure_samples.rs \
  crates/trading-runtime/src/app/microstructure_settlement.rs \
  crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/tests/microstructure_samples.rs
git commit -m "refactor: share microstructure settlement lifecycle"
```

**Step 4: Migrate Alpha Paper**

Keep fill assumptions, payoff, paper row schema and runtime decision behavior local. Replace only common Kernel task and delivery plumbing.

**Step 5: Run focused tests and commit**

```bash
cargo test -p trading-runtime paper_settlement
cargo test -p trading-runtime paper
git add crates/trading-runtime/src/app/paper.rs \
  crates/trading-runtime/src/app/paper_settlement.rs \
  crates/trading-runtime/src/app/kernel_collector.rs \
  crates/trading-runtime/src/app/mod.rs \
  crates/trading-runtime/src/app/tests/paper.rs
git commit -m "refactor: share alpha paper settlement lifecycle"
```

### Task 8: Remove superseded shells and verify the complete milestone

**Files:**
- Modify or delete only if empty: the six `crates/trading-runtime/src/app/*_settlement.rs` modules
- Modify: `crates/trading-runtime/src/app/mod.rs`
- Modify: `tests/architecture_boundaries.rs`
- Modify: `docs/refactor/2026-08-17-milestones.md`

**Step 1: Prove each remaining line has domain responsibility**

Inspect the six settlement modules. Move no probability or outcome math into the shared skeleton. Delete a module only if all remaining behavior is represented by domain functions in its owning collector plus the shared adapter.

**Step 2: Add architecture enforcement**

Require App settlement registration and typed CSV delivery to pass through `kernel_collector`. Reject new direct copies of the generic `SettlementTaskDraft::new`/`CsvSettlementSink::deliver_once` combination in the six domain adapters while allowing genuinely domain-specific resolve functions.

**Step 3: Run complete verification**

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
bash scripts/tests/test_start_services.sh
```

Also run the established launcher and process-cleanup shell tests discovered under `scripts/tests/`.

Expected: all PASS; no strategy probability, schema or output golden difference.

**Step 4: Measure final reduction**

Report production Rust, test Rust and script/config LOC separately. Expected total production net reduction: 2,500–4,000 lines; hard acceptance floor: 2,000 lines.

**Step 5: Commit final cleanup**

```bash
git add crates/trading-runtime/src/app tests/architecture_boundaries.rs \
  docs/refactor/2026-08-17-milestones.md
git commit -m "refactor: complete shared app kernel collector lifecycle"
```
