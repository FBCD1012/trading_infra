# OOS lifecycle consolidation design

## Goal

Reduce repeated fixed-window OOS filesystem and lifecycle scaffolding across M2, M3, M4,
Lead5m, and Path Risk without changing any model mathematics, probability metrics, release gates,
settlement clocks, schemas, paths, or CLI output.

The phase must reduce production Rust by at least 300 lines under
`refactor-source-metrics.v1`. Test movement, macros, generated code, compressed formatting, and
comment deletion do not count toward this gate.

## Chosen approach

Use small, composable lifecycle primitives instead of a trait-driven universal engine.

The rejected alternatives are:

- A universal trait/state engine. It could remove more call-site code, but it would force five
  different event, identity, settlement, and report contracts into one abstraction and make
  compatibility failures harder to localize.
- Macro-generated lifecycle code. It would reduce visible source without reducing operational
  complexity and would violate the refactor's honest-code-reduction rule.

## Ownership

The shared orchestration belongs to the research layer. It must not enter `trading-core`, because
it performs filesystem work, and it must not make runtime depend on the `trading-research` crate.
Until the root research implementation is physically moved into the dedicated crate, the owner is
`src/research/oos_lifecycle.rs`, adjacent to the current root research implementations.

Generic filesystem mechanics continue to belong to `trading-infra`. The research lifecycle layer
may compose those mechanics, but it must not reimplement temporary-file allocation, JSON atomic
replacement, CSV quoting, path locking, or process-lock semantics.

## Shared components

The initial API is deliberately concrete and narrow:

- `ensure_empty_output_dir`: validate the existing empty-directory contract and create the output
  directory with caller-provided error context.
- `load_json`: deserialize a typed state, identity, or report with a caller-provided artifact label.
  Schema validation remains in the model-specific caller.
- `persist_json_pair`: atomically write two independently typed JSON values in the exact order
  supplied by the caller. The caller chooses state-first or report-first to preserve crash behavior.
- `initialize_csv_set`: create one or more immutable header-only CSV files using existing
  `trading-infra` create-new semantics.
- `append_preformatted_rows`: append caller-rendered rows, preserve their exact bytes and order,
  and apply the caller's existing flush/sync requirement. It does not understand event fields.

No shared component computes probabilities, builds reports, chooses event identities, decides
idempotency, or acquires a process lock.

## Per-model responsibility

Each model keeps:

- identity and protocol validation;
- source cutoff and causal admission;
- event deduplication and conflict handling;
- feature construction and probability inference;
- settlement direction and timing;
- Brier, Log Loss, AUC, ECE, bootstrap, release gates, and blockers;
- JSON structs, CSV columns, numeric formatting, and public function names;
- lock selection and conflict text.

M2, M3, M4, and Lead5m retain their existing exclusive/advisory lock behavior. Path Risk retains
its recoverable PID-owner lock and its multi-file prediction/settlement/coverage ledgers.

## Data and failure flow

The logical update sequence remains model-owned:

1. Acquire the model's existing lock.
2. Load and validate typed identity/state.
3. Read the model-specific causal source.
4. Compute new predictions or settlements and reject conflicts.
5. Append exact CSV rows using the shared append primitive.
6. Build the unchanged model-specific report.
7. Persist report/state in the model's existing order.

If CSV append succeeds and JSON persistence fails, restart recovery must behave exactly as before.
The shared code therefore does not introduce a transaction spanning append-only CSV and JSON.

## Migration order

1. M3 Future OOS: smallest lifecycle and a paired M2 source.
2. M4 Future OOS: two-head events with isolated report math.
3. M2 Future OOS: larger lifecycle plus feature ledger rotation.
4. Lead5m Future OOS: append-prefix recovery and audit reasons.
5. Path Risk Future OOS: recoverable lock and three ledgers.

Every model migration is an independent commit and can be reverted without reverting the shared
primitive or another model.

## Testing and compatibility gates

Before migrating a caller, tests must freeze:

- header-only initialization bytes;
- representative appended CSV bytes and ordering;
- state/report pretty JSON bytes and trailing newline;
- lock conflict text;
- restart after partial persistence;
- duplicate update idempotency;
- model-specific public output and metrics.

Each caller first gains a failing architecture assertion that rejects its local generic lifecycle
mechanics. The caller is then migrated and its complete focused suite must pass. The phase closes
only after formatting, workspace checks, the full workspace suite, startup-script tests, release
build, dependency audit, and exact source metrics pass.

## Explicit non-goals

- No fitted-model retraining or recalibration.
- No changes to OOS sample admission or release thresholds.
- No schema or artifact version changes.
- No CLI redesign.
- No generalized callback-driven OOS engine.
- No automatic trading or process startup.
