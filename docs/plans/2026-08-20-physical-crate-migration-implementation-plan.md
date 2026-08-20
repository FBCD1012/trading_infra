# Physical Crate Migration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Physically move research and realtime implementations into their owning workspace crates,
reduce the root package to realtime CLI plus compatibility forwarding, consolidate duplicated
research infrastructure, and defer Clippy cleanup until ownership is stable.

**Architecture:** Migrate leaf research families first, then shared contracts, then the remaining
research and runtime families. Every slice removes its former production owner in the same commit
and is guarded by source-ownership tests plus existing fixed-output regressions. Temporary
compatibility re-exports are feature-gated, named, and removed before the final gate.

**Tech Stack:** Rust 2024 workspace, Cargo features and binary targets, Tokio, Clap, Serde,
Rusqlite, `trading-core`, `trading-infra`, architecture tests, fixed-output integration tests.

---

## Global constraints

- Work only in `/Users/dongqing/trading_system/.worktrees/project-structure-refactor` on
  `codex/project-structure-refactor`.
- Do not start trading, Liquidity, Polymarket, Crowd Entry, OOS, or supervisor processes before the
  final dry-run task.
- Do not modify model coefficients, formulas, floating-point operation order, seeds, thresholds,
  schemas, artifact paths, CLI text, or settlement clocks.
- Use `apply_patch` for source edits. Mechanical file moves may use `git mv`, followed immediately
  by focused import patches.
- Every production batch begins with a failing architecture test, runs focused tests, then runs the
  full workspace suite, and ends in an independent commit.

### Task 1: Add physical-ownership metrics and failure gates

**Files:**
- Modify: `scripts/refactor_metrics.py`
- Modify: `tests/refactor_metrics_cli.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Write the failing metric test**

Extend `tests/refactor_metrics_cli.rs` to require per-owner production counts:

```rust
assert!(report["current"]["owners"]["root"].is_number());
assert!(report["current"]["owners"]["trading_core"].is_number());
assert!(report["current"]["owners"]["trading_infra"].is_number());
assert!(report["current"]["owners"]["trading_runtime"].is_number());
assert!(report["current"]["owners"]["trading_research"].is_number());
```

Add an architecture test that fails while M2/M4 are still physically root-owned:

```rust
#[test]
fn m2_and_m4_research_are_physically_owned_by_trading_research() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(root.join("crates/trading-research/src/ten_minute_m2/mod.rs").exists());
    assert!(root.join("crates/trading-research/src/ten_minute_m4/mod.rs").exists());
    assert!(!root.join("src/research/ten_minute_m2").exists());
    assert!(!root.join("src/research/ten_minute_m4").exists());
}
```

**Step 2: Verify RED**

Run:

```bash
cargo test --test refactor_metrics_cli --test architecture_boundaries \
  m2_and_m4_research_are_physically_owned_by_trading_research
```

Expected: FAIL because owner metrics and destination modules do not yet exist.

**Step 3: Implement only owner metrics**

Add deterministic path ownership to `scripts/refactor_metrics.py`:

```python
def source_owner(path: str) -> str:
    if path.startswith("crates/trading-core/"):
        return "trading_core"
    if path.startswith("crates/trading-infra/"):
        return "trading_infra"
    if path.startswith("crates/trading-runtime/"):
        return "trading_runtime"
    if path.startswith("crates/trading-research/"):
        return "trading_research"
    return "root"
```

Aggregate the already-computed per-file production counts without changing the metric policy.

**Step 4: Verify the metric test passes and the ownership test still fails**

Run the two tests separately. Expected: metric PASS; physical ownership FAIL.

**Step 5: Commit**

```bash
git add scripts/refactor_metrics.py tests/refactor_metrics_cli.rs tests/architecture_boundaries.rs
git commit -m "test: measure physical crate ownership"
```

### Task 2: Physically move the M2/M3 research family

**Files:**
- Move: `src/research/ten_minute_m2.rs` or `src/research/ten_minute_m2/mod.rs` to
  `crates/trading-research/src/ten_minute_m2/mod.rs`
- Move: `src/research/ten_minute_m2/**` to `crates/trading-research/src/ten_minute_m2/**`
- Modify: `crates/trading-research/src/lib.rs`
- Modify: `crates/trading-research/Cargo.toml`
- Modify: M2/M3 integration tests under `tests/`
- Modify: `src/research/mod.rs`

**Step 1: Add a failing public-surface test**

Change one focused test, beginning with `tests/ten_minute_m2_model.rs`, to import:

```rust
use trading_research::ten_minute_m2::{
    freeze_m2_model, predict_m2_probability, validate_m2_model,
};
```

**Step 2: Verify RED**

Run `cargo test --test ten_minute_m2_model`. Expected: FAIL because the module is not exported.

**Step 3: Move the implementation and patch internal imports**

Export it from `crates/trading-research/src/lib.rs`:

```rust
pub mod ten_minute_m2;
```

Replace root research helper imports with direct shared owners:

```rust
use trading_core::oos_kernel::{sha256_hex, sha256_prefixed, serialized_sha256_prefixed};
use crate::oos_lifecycle::OosRuntimeLayout;
use crate::probability_metrics::*;
```

Move `oos_lifecycle.rs`, `oos_kernel.rs`, and `probability_metrics.rs` into or re-export them from
the research crate before compiling M2. Add only dependencies actually required by moved code.

**Step 4: Migrate all M2/M3 tests to the true owner**

Update `tests/ten_minute_m2_*` and `tests/ten_minute_m3_*` imports from
`trading_system::research::ten_minute_m2` to `trading_research::ten_minute_m2`.

**Step 5: Remove the root production owner**

Delete the M2 module declaration from `src/research/mod.rs`. Do not leave a default-feature
re-export. If a root research command still needs a temporary route, use an explicitly named
optional `research-compat` feature and add a removal assertion to Task 6.

**Step 6: Verify GREEN**

Run:

```bash
cargo test -p trading-research
cargo test --test ten_minute_m2_model --test ten_minute_m2_training \
  --test ten_minute_m2_dataset --test ten_minute_m2_artifact \
  --test ten_minute_m2_future_oos --test ten_minute_m2_live_shadow \
  --test ten_minute_m3_v3_calibration --test ten_minute_m3_v3_1_calibration
```

Expected: PASS with unchanged model versions, hashes, metrics, and fixture bytes.

**Step 7: Commit**

```bash
git add crates/trading-research src/research tests Cargo.toml Cargo.lock
git commit -m "refactor: move m2 and m3 research into research crate"
```

### Task 3: Physically move the M4 research family

**Files:**
- Move: `src/research/ten_minute_m4.rs` or `src/research/ten_minute_m4/mod.rs` to
  `crates/trading-research/src/ten_minute_m4/mod.rs`
- Move: `src/research/ten_minute_m4/**` to `crates/trading-research/src/ten_minute_m4/**`
- Modify: `crates/trading-research/src/lib.rs`
- Modify: M4 integration tests under `tests/`
- Modify: `src/research/mod.rs`

**Step 1: Change `tests/ten_minute_m4_model.rs` to import the new owner and verify RED.**

**Step 2: Move all M4 modules and use `crate::ten_minute_m2` for M2 contracts.**

**Step 3: Migrate every `tests/ten_minute_m4_*` import to `trading_research`.**

**Step 4: Remove the root M4 module declaration and verify the architecture test now passes.**

Run:

```bash
cargo test -p trading-research
cargo test --test ten_minute_m4_model --test ten_minute_m4_training \
  --test ten_minute_m4_dual_head_model --test ten_minute_m4_dual_head_training \
  --test ten_minute_m4_future_oos --test ten_minute_m4_phase_structure \
  --test ten_minute_m4_recovery --test ten_minute_m4_report
cargo test --test architecture_boundaries \
  m2_and_m4_research_are_physically_owned_by_trading_research
```

Expected: PASS with fixed artifact identities and probabilities unchanged.

**Step 5: Commit**

```bash
git add crates/trading-research src/research tests Cargo.toml Cargo.lock
git commit -m "refactor: move m4 research into research crate"
```

### Task 4: Move Path Risk and M0 research families

**Files:**
- Move: `src/research/ten_minute_path_risk*` to `crates/trading-research/src/`
- Move: `src/research/ten_minute_m0_*` to `crates/trading-research/src/`
- Move: model-specific candidate/recovery helpers required only by those families
- Modify: `crates/trading-research/src/lib.rs`
- Modify: Path Risk and M0 integration tests
- Modify: `src/research/mod.rs`

**Step 1: Add failing ownership assertions for Path Risk and M0.**

**Step 2: Verify RED with `cargo test --test architecture_boundaries`.**

**Step 3: Move Path Risk, patch only ownership imports, and run all `ten_minute_path_risk_*`
tests.**

**Step 4: Commit Path Risk independently.**

**Step 5: Move M0 dataset, probability, validation, Lead5m, and Lead5m OOS as one causally complete
family.**

**Step 6: Run all `ten_minute_m0_*` and Lead5m tests and commit M0 independently.**

Expected: no source reader, admission rule, model hash, OOS gate, or output path changes.

### Task 5: Move remaining research and shared model contracts

**Files:**
- Move: remaining `src/research/**` implementations to `crates/trading-research/src/**`
- Move/split: `src/features/ten_minute_model.rs` into `trading-core`
- Move/split: frozen inference contracts from `src/alpha/ten_minute_fair_value.rs` into
  `trading-core`
- Modify: `src/features/mod.rs`, `src/alpha/mod.rs`, `crates/trading-core/src/lib.rs`
- Modify: all affected tests and runtime imports

**Step 1: Add a failing architecture test requiring root `src/research/mod.rs` to contain no
implementation modules.**

**Step 2: Freeze the existing fair-model serialized bytes and fixed prediction in a core
compatibility test.**

**Step 3: Move only data structures and inference code required by both runtime and research into
core; leave fitting and validation in research.**

**Step 4: Move Cross-market, Microstructure, candidate mining, pricing reports, Poly reports,
Markov, and backtest/research report ownership into `trading-research`.**

**Step 5: Run focused suites, then `cargo test --workspace --all-targets`.**

**Step 6: Commit each research family independently; do not make one aggregate commit.**

### Task 6: Give `trading_research` its own CLI and remove root research dispatch

**Files:**
- Create: `crates/trading-research/src/main.rs`
- Create: `crates/trading-research/src/cli.rs`
- Move: research command modules from `src/main/dispatch/**` into
  `crates/trading-research/src/commands/**`
- Modify: `src/main/cli.rs`, `src/main/dispatch.rs`, `src/main/ownership.rs`, `src/main.rs`
- Modify: `tests/research_cli_split.rs`, `tests/architecture_boundaries.rs`

**Step 1: Extend `tests/research_cli_split.rs` with a failing test proving a representative research
command is parsed and executed by the research package without loading root dispatch.**

**Step 2: Add the research binary target to the research package and move research-only Clap
types.**

**Step 3: Keep root ownership detection based on the first raw argument and forward before Clap
parsing.**

**Step 4: Delete root research dispatch modules and any `research-compat` feature introduced in
Tasks 2–5.**

**Step 5: Verify byte-identical stdout/stderr and exit codes for representative success, parse
failure, and runtime-command rejection cases.**

**Step 6: Commit.**

### Task 7: Move Liquidity and transport implementation into `trading-runtime`/`trading-infra`

**Files:**
- Move: `src/liquidity/**` to `crates/trading-runtime/src/liquidity/**`, except generic transport or
  storage mechanics that belong in infra
- Move: reusable Binance/Polymarket transport from `src/exchange/**` to
  `crates/trading-infra/src/exchange/**`
- Modify: `crates/trading-runtime/src/lib.rs`, `crates/trading-infra/src/lib.rs`
- Modify: runtime and Liquidity tests

**Step 1: Add failing physical-owner and forbidden-dependency architecture tests.**

**Step 2: Move transport first and preserve reconnect, freshness, and timestamp behavior.**

**Step 3: Move Liquidity domain/runtime modules, preserving public compatibility only through the
runtime crate.**

**Step 4: Run all Liquidity, order-book, depth archive, service, monitor, and startup-script tests.**

**Step 5: Commit transport and Liquidity as separate slices.**

### Task 8: Move Crowd Entry and App into `trading-runtime`

**Files:**
- Move: `src/crowd_entry/**` to `crates/trading-runtime/src/crowd_entry/**`
- Move: `src/app.rs` and `src/app/**` to `crates/trading-runtime/src/app/**`
- Move: runtime-only Alpha orchestration, display, state planning, and paper observation dependencies
- Modify: `crates/trading-runtime/Cargo.toml`, `crates/trading-runtime/src/lib.rs`
- Modify: Crowd Entry/App integration tests

**Step 1: Add failing ownership tests for Crowd Entry and App.**

**Step 2: Move Crowd Entry as a complete runtime family and run fixed-seed Monte Carlo, settlement,
display, and persistence suites.**

**Step 3: Move App orchestration and run runtime, display, paper, startup, shutdown, and Kernel
registration suites.**

**Step 4: Confirm `trading-runtime` has no `trading-research` dependency or source reference.**

**Step 5: Commit Crowd Entry and App separately.**

### Task 9: Reduce root `trading_system` to realtime CLI and forwarding

**Files:**
- Modify: `src/lib.rs`
- Modify: `src/main.rs`
- Modify: `src/main/cli.rs`, `src/main/dispatch.rs`, `src/main/ownership.rs`
- Modify: root `Cargo.toml`
- Modify: `tests/architecture_boundaries.rs`, `tests/research_cli_split.rs`

**Step 1: Add a failing test that permits only CLI/forwarding modules in the root package.**

**Step 2: Remove migrated module declarations and dependencies from the root package.**

The root normal dependencies should be limited to the realtime CLI shell and `trading-runtime`;
research dependencies are forbidden.

**Step 3: Verify runtime commands still execute and old research commands still forward without
additional terminal text.**

**Step 4: Run `cargo tree -p trading_system` and record the realtime dependency surface.**

**Step 5: Commit.**

### Task 10: Consolidate numerical training and OOS lifecycle for real reduction

**Files:**
- Create/modify: `crates/trading-research/src/numerics.rs`
- Modify: M0/M2/M4 fitting modules
- Modify: `crates/trading-research/src/oos_lifecycle.rs`
- Modify: M2/M3/M4/Lead5m/Path Risk OOS modules
- Modify: fixed-output compatibility tests

**Step 1: Add golden tests for each existing solver's coefficients and each OOS model's persisted
bytes before changing ownership.**

**Step 2: Verify a new architecture test fails while multiple private Gaussian solvers and logistic
fit loops remain.**

**Step 3: Introduce explicit numerical policies that preserve iteration count, regularization,
pivot behavior, clipping, and convergence tests.**

**Step 4: Migrate one caller per commit and verify exact outputs after each caller.**

**Step 5: Consolidate only filesystem/state lifecycle steps common to all OOS families; keep event
admission, inference, settlement, metrics, and release gates model-owned.**

**Step 6: Require at least 1,000 net production lines removed across numerical and OOS callers, or
stop and report why the abstraction is not honest.**

### Task 11: Remove transitional Settlement lane modes

**Files:**
- Modify: `src/config/settlement.rs` or its new owning-crate path
- Remove production use: `src/settlement/shadow.rs` or its new owning-crate path
- Modify: configuration and Settlement tests
- Move historical adapter equivalence support to `tests/support/**`

**Step 1: Add failing tests that reject public `Legacy`/`Shadow` runtime modes while accepting the
existing all-`kernel` configuration.**

**Step 2: Remove `SettlementLaneMode` and runtime shadow reconciliation exports.**

**Step 3: Preserve historical readers and byte-equivalence fixtures as test-only support.**

**Step 4: Verify all seven lanes register, settle, retry, recover, acknowledge, and archive through
Kernel ownership.**

**Step 5: Commit.**

This task must not remove Crowd Entry dual-shadow research or generic uses of the word `shadow`.

### Task 12: Clippy, final metrics, release build, and dry-run

**Files:**
- Modify only files named by current Clippy diagnostics
- Update: `docs/refactor/2026-08-17-baseline-and-progress.md`
- Create: final physical-migration verification report under `docs/refactor/`

**Step 1: Run Clippy without edits and classify diagnostics into behavior-neutral, interface,
allocation/layout, numerical, and test-only groups.**

**Step 2: Fix behavior-neutral diagnostics first. Add tests before interface or allocation changes.
Do not change numerical loops merely to satisfy a lint.**

**Step 3: Run final verification:**

```bash
cargo fmt --all --check
cargo check --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --all-targets --quiet
cargo build --workspace --release
python3 scripts/refactor_metrics.py --baseline pre-refactor-20260817 --format json
```

Expected: all commands PASS; production source is at or below the approved release gate and the
realtime-dependent source reduction is at least 40%.

**Step 4: Validate production configuration read-only and record both binary hashes, sizes, build
duration, and dependency trees.**

**Step 5: Start only the approved dry-run stack: Liquidity, Polymarket, strategy dry-run, Crowd
Entry, M2, M4, and Path Risk research recorders. Never enable formal trading.**

**Step 6: Observe for two hours and at least twelve complete ten-minute windows. Require no schema
rotation, settlement backlog, recovery error, duplicate event, or fixed-output drift.**

**Step 7: Stop all dry-run processes, write the verification report, and commit it independently.**

## Completion criteria

The phase is complete only when physical ownership, source reduction, realtime dependency
reduction, compatibility, full regression, Clippy, release build, and dry-run gates all pass. A
green architecture test against empty facade crates is not completion.
