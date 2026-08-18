# OOS Lifecycle Consolidation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Consolidate repeated fixed-window OOS initialization, typed JSON loading/commit, durable
preformatted CSV append, and restart scaffolding while preserving every model-specific probability,
gate, clock, schema, byte, and public command.

**Architecture:** Add byte-oriented append support to `trading-infra`, then compose it through a
small research-owned lifecycle module. Migrate M3, M4, M2, Lead5m, and Path Risk independently;
each caller retains locks, identity checks, event admission, report mathematics, and persistence
order.

**Tech Stack:** Rust 2024 workspace, `serde`, `serde_json`, `anyhow`, existing `trading-core` and
`trading-infra`, architecture integration tests, `refactor-source-metrics.v1`.

---

## Frozen constraints

- Do not change model inference, floating-point operation order, probability metrics, release
  gates, blockers, event identity, sample admission, or settlement timestamps.
- Do not change CSV headers, column order, numeric formatting, JSON fields/order, trailing newline,
  paths, schema versions, CLI output, or lock conflict text.
- Append-only CSV and atomic JSON remain separate durability boundaries; do not invent a transaction
  across them.
- M2/M3/M4/Lead5m keep their current lock kinds. Path Risk keeps `RecoverablePidLock`.
- Every model migration is an independent commit.
- Phase completion requires at least 300 fewer production Rust lines than `cdc88b0` under
  `refactor-source-metrics.v1`.

### Task 1: Add shared byte-preserving OOS lifecycle primitives

**Files:**

- Modify: `crates/trading-infra/src/storage/managed_csv.rs`
- Create: `src/research/oos_lifecycle.rs`
- Modify: `src/research.rs`
- Create: `tests/shared_oos_lifecycle.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Write failing infrastructure tests**

Add tests requiring a new raw-row append API to:

- append rows exactly once in supplied order;
- add exactly one `\n` after each row and never reinterpret commas or quotes;
- create no header implicitly;
- optionally call `sync_all` through an explicit durability enum;
- serialize concurrent writers through the existing canonical path lock;
- perform no write for an empty row slice.

Add `tests/shared_oos_lifecycle.rs` tests for the intended research API:

```rust
let layout = OosRuntimeLayout::new(&root, "state.json", "report.json");
layout.ensure_empty_output_dir()?;
layout.initialize_csv_set(&[("events.csv", "a,b"), ("audit.csv", "x,y")])?;
layout.persist_json_pair((&report, "report"), (&state, "state"))?;
let restored: State = layout.load_json("state.json", "test state")?;
```

Freeze empty-directory rejection, exact header bytes, pretty durable JSON bytes, caller-selected
write order, typed round trip, and error labels.

**Step 2: Verify RED**

Run:

```bash
cargo test -p trading-infra storage::managed_csv::tests::raw_rows
cargo test --test shared_oos_lifecycle
```

Expected: FAIL because `append_preformatted_rows`, `AppendDurability`, and `OosRuntimeLayout` do not
exist.

**Step 3: Implement the minimal APIs**

In `managed_csv.rs`, add:

```rust
pub enum AppendDurability { Buffered, FileSync }

pub fn append_preformatted_rows(
    path: impl AsRef<Path>,
    rows: &[String],
    durability: AppendDurability,
) -> anyhow::Result<()>;
```

Reuse `with_path_lock`; open only in append mode; write each supplied row followed by one newline;
sync only for `FileSync`.

In `oos_lifecycle.rs`, implement only:

- `OosRuntimeLayout::new` and `path`;
- `ensure_empty_output_dir`;
- `initialize_csv_set` using `managed_csv::initialize_new`;
- `load_json<T: DeserializeOwned>` with artifact context;
- `persist_json_pair<A: Serialize, B: Serialize>` using durable pretty JSON in argument order;
- a direct re-export or thin call to `append_preformatted_rows` only if it deletes more caller code
  than it adds.

Do not add callbacks, model traits, schema validation, report construction, or locking.

**Step 4: Add the ownership guard and verify GREEN**

Require `src/research/oos_lifecycle.rs` to own `OosRuntimeLayout`, and forbid another production
definition. Require raw append mechanics to exist only in `trading-infra`.

Run:

```bash
cargo fmt --check
cargo test -p trading-infra
cargo test --test shared_oos_lifecycle --test architecture_boundaries
```

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-infra/src/storage src/research.rs src/research/oos_lifecycle.rs tests
git commit -m "refactor: add shared OOS lifecycle primitives"
```

### Task 2: Migrate M3 Future OOS

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3/future_lifecycle.rs`
- Modify: `src/research/ten_minute_m2/calibration_v3/future_support.rs`
- Modify: `tests/ten_minute_m3_v3_calibration.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze M3 bytes and restart semantics**

Extend the M3 suite to assert exact header-only event bytes, representative appended event bytes,
state/report trailing newline, persisted write order under an injected second-write failure, lock
conflict text, duplicate-update idempotency, and restart recovery.

**Step 2: Add a failing architecture assertion**

Reject local M3 definitions of JSON read/pretty-write, output-directory empty checks, header-only
CSV creation, and manual `OpenOptions`/`BufWriter` event append.

Run:

```bash
cargo test --test architecture_boundaries m3_future_oos_uses_shared_lifecycle
```

Expected: FAIL while M3 owns those mechanics.

**Step 3: Migrate M3**

Use `OosRuntimeLayout` for initialization, typed state/report load, and state/report persistence.
Render event rows with the existing formatting expression and append them through
`append_preformatted_rows(FileSync)`. Keep `ExclusiveSentinelLock`, identity validation, causal
source pairing, report calculations, filenames, and argument order unchanged. Delete helpers that
only forward to shared lifecycle or filesystem mechanics.

**Step 4: Verify**

```bash
cargo test --test ten_minute_m3_v3_calibration --test ten_minute_m3_v3_1_calibration
cargo test --test ten_minute_m2_future_oos
cargo test --test architecture_boundaries m3_future_oos_uses_shared_lifecycle
```

Expected: PASS with unchanged fixtures.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3 tests
git commit -m "refactor: migrate M3 OOS lifecycle"
```

### Task 3: Migrate M4 Future OOS

**Files:**

- Modify: `src/research/ten_minute_m4/future_oos.rs`
- Modify: `tests/ten_minute_m4_future_oos.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze M4 persistence behavior**

Add exact tests for identity/state/report JSON, header and settled/unsettled event rows, update
ordering, two-head idempotency, changed-label conflict, and restart after CSV persistence but before
JSON persistence.

**Step 2: Verify the architecture test fails**

Forbid local M4 empty-directory checks, generic typed JSON loading, header creation, `.csv.pending`
replacement, and manual preformatted event writing.

Run:

```bash
cargo test --test architecture_boundaries m4_future_oos_uses_shared_lifecycle
```

Expected: FAIL.

**Step 3: Migrate M4**

Use the shared layout for output initialization, typed load, and caller-ordered JSON commit. Render
the complete event file with the same phase labels, escaping, decimal precision, and newline bytes;
use the shared atomic byte primitive for replacement because M4 rewrites its complete ledger rather
than appending additions. Do not convert M4 to append semantics. Delete the local predictable
`.csv.pending` implementation.

**Step 4: Verify**

```bash
cargo test --test ten_minute_m4_future_oos --test ten_minute_m4_cli
cargo test --test ten_minute_m4_dual_head_model --test ten_minute_m4_dual_head_training
cargo test --test architecture_boundaries m4_future_oos_uses_shared_lifecycle
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/future_oos.rs tests
git commit -m "refactor: migrate M4 OOS lifecycle"
```

### Task 4: Migrate M2 Future OOS and feature ledger

**Files:**

- Modify: `src/research/ten_minute_m2/future_oos.rs`
- Modify: `tests/ten_minute_m2_future_oos.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze both M2 ledgers**

Assert exact event and feature-ledger headers/rows, feature-ledger legacy rotation name and bytes,
model directory initialization, JSON write order, duplicate event handling, restart recovery, and
the existing release-gate report.

**Step 2: Verify RED**

Add an architecture assertion forbidding local generic JSON load/commit, event append loops, and
header-only initialization while explicitly allowing M2's feature-ledger schema-rotation decision.

Run:

```bash
cargo test --test architecture_boundaries m2_future_oos_uses_shared_lifecycle
```

Expected: FAIL.

**Step 3: Migrate M2**

Use shared initialization/load/pair persistence. Keep `prepare_feature_ledger` as protocol logic,
but delegate actual header creation and raw row append. Preserve `BufWriter` only where the full
feature ledger is deliberately rewritten and verified; otherwise use shared raw append. Keep
candidate model loading, source fingerprint checks, admission, metric math, and report structs.

**Step 4: Verify**

```bash
cargo test --test ten_minute_m2_future_oos --test ten_minute_m2_artifact
cargo test --test ten_minute_m2_dataset --test ten_minute_m2_training
cargo test --test ten_minute_m3_v3_calibration
cargo test --test architecture_boundaries m2_future_oos_uses_shared_lifecycle
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/future_oos.rs tests
git commit -m "refactor: migrate M2 OOS lifecycle"
```

### Task 5: Migrate Lead5m Future OOS

**Files:**

- Modify: `src/research/ten_minute_m0_lead5m_oos/lifecycle.rs`
- Modify: `src/research/ten_minute_m0_lead5m_oos/persistence.rs`
- Modify: `tests/ten_minute_m0_lead5m_oos.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze append-prefix recovery**

Freeze exact event/audit CSV bytes, reference identity JSON, state/report JSON, append-before-state
crash recovery, canonical event deduplication, mutated reference rejection, lock conflict, and
block-bootstrap report output.

**Step 2: Verify RED**

Forbid Lead5m-local generic directory initialization, JSON load/pair commit, and raw append
mechanics. Explicitly allow its prefix hash verification and audit-reason rendering.

Run:

```bash
cargo test --test architecture_boundaries lead5m_future_oos_uses_shared_lifecycle
```

Expected: FAIL.

**Step 3: Migrate Lead5m**

Use the shared layout and raw append API. Keep the advisory lock, append-prefix hash, source cutoff,
canonical identity, audit reasons, block bootstrap, release state, and existing append-before-state
order. Delete persistence helpers that only open, write, sync, deserialize, or atomically replace.

**Step 4: Verify**

```bash
cargo test --test ten_minute_m0_lead5m_oos --test ten_minute_m0_lead5m
cargo test --test ten_minute_m0_cli --test shared_oos_kernel
cargo test --test architecture_boundaries lead5m_future_oos_uses_shared_lifecycle
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_lead5m_oos tests
git commit -m "refactor: migrate Lead5m OOS lifecycle"
```

### Task 6: Migrate Path Risk Future OOS

**Files:**

- Modify: `src/research/ten_minute_path_risk/future_oos/lifecycle.rs`
- Modify: `src/research/ten_minute_path_risk/future_oos/persistence.rs`
- Modify: `tests/ten_minute_path_risk_future_oos.rs`
- Modify: `tests/architecture_boundaries.rs`

**Step 1: Freeze the three-ledger contract**

Freeze prediction, settlement, and coverage CSV bytes; identity/state/report JSON bytes; structural
and non-structural initialization; recoverable-PID conflict/dead-owner behavior; partial-phase
restart; settlement idempotency; and exact report fields.

**Step 2: Verify RED**

Forbid local generic JSON load/pair commit and manual file open/write/sync append loops. Allow three
model-specific row renderers, the recoverable lock, coverage semantics, and event state transitions.

Run:

```bash
cargo test --test architecture_boundaries path_risk_future_oos_uses_shared_lifecycle
```

Expected: FAIL.

**Step 3: Migrate Path Risk**

Use shared layout operations and `append_preformatted_rows(FileSync)` independently for each
ledger. Keep row selection, phase ordering, structural feature transformation, settlement coverage,
and recoverable locking unchanged. Delete only generic filesystem helpers.

**Step 4: Verify**

```bash
cargo test --test ten_minute_path_risk_future_oos --test ten_minute_path_risk_cli
cargo test --test ten_minute_path_risk_artifact --test ten_minute_path_risk_model
cargo test --test architecture_boundaries path_risk_future_oos_uses_shared_lifecycle
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/future_oos tests
git commit -m "refactor: migrate Path Risk OOS lifecycle"
```

### Task 7: Remove residual wrappers and verify the phase

**Files:**

- Modify: `tests/architecture_boundaries.rs`
- Create: `docs/refactor/2026-08-18-oos-lifecycle-consolidation-report.md`
- Modify or delete: only forwarding helpers identified by the final audit

**Step 1: Audit residual mechanics**

Run:

```bash
rg -n "OpenOptions|BufWriter|write_pretty_durable|initialize_new|append_preformatted_rows|fn load_.*state|fn persist_.*state" \
  src/research/ten_minute_m2 src/research/ten_minute_m4 \
  src/research/ten_minute_m0_lead5m_oos src/research/ten_minute_path_risk/future_oos
```

Classify every result as model protocol, full-ledger rewrite, or removable generic mechanics.

**Step 2: Remove only pure forwarding helpers**

Migrate remaining internal calls directly to the shared owner and tighten architecture guards. Do
not delete business-specific row renderers or validation merely to satisfy the search.

**Step 3: Run complete verification**

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets --quiet
git diff --check
cargo build --workspace --release
```

Run the complete test suite with local-port permission when sandboxed. Startup-script tests must
remain part of the workspace run.

**Step 4: Enforce measurement gates**

Run:

```bash
python3 scripts/refactor_metrics.py --baseline cdc88b0 --format json
python3 scripts/refactor_metrics.py --baseline pre-refactor-20260817 --format json
```

The phase fails if production Rust is not at least 300 lines lower than `cdc88b0`. Record raw and
production lines, oversized files, shell lines, release binary sizes/hashes, build/test duration,
dependency direction, exact residual exceptions, and all compatibility results.

**Step 5: Commit**

```bash
git add crates src tests docs/refactor
git commit -m "docs: verify OOS lifecycle consolidation"
```

## Phase exit criteria

- Shared lifecycle code owns only generic research persistence/orchestration.
- Every model keeps its mathematics, clock, identity, gate, schema, and lock semantics.
- All fixed bytes, restart, conflict, and idempotency tests pass.
- Runtime does not depend on research and core remains filesystem-free.
- Production Rust decreases by at least 300 lines relative to `cdc88b0`.
- The full workspace suite and release build pass without starting live services or trading.
