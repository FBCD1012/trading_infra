# Physical crate migration and real code reduction design

## Goal

Complete the physical workspace split that the project-structure refactor has so far only
established at the dependency-boundary level. Move the actual research and runtime implementations
out of the root crate, reduce duplicate numerical and OOS infrastructure, retire transitional
Settlement lane modes, and leave Clippy cleanup until the architectural ownership is stable.

This phase changes source ownership only. It must not change fitted parameters, model mathematics,
floating-point operation order, Monte Carlo seeds, probability outputs, settlement clocks, CSV or
JSON fields, SQLite schemas, artifact paths, CLI text, exit codes, or trading authorization.

## Current problem

The workspace declares `trading-core`, `trading-infra`, `trading-runtime`, and
`trading-research`, but most implementation code remains in the root package. At the design
checkpoint:

- `trading-runtime` owns only its shutdown helper;
- `trading-research` contains only compatibility re-exports;
- both release binaries are approximately the same size;
- the root package still declares the combined runtime and research dependency set;
- production source is 114,246 lines versus the 90,350-line release target.

Passing dependency-direction tests is therefore necessary but not sufficient. Completion requires
physical source ownership and a measurably smaller realtime dependency surface.

## Chosen migration strategy

Use reversible vertical slices. First move shared domain contracts into `trading-core`, then move
one complete model or runtime family at a time to its owning crate. Each slice removes the original
root implementation in the same commit; copying code and leaving two production owners is
forbidden.

Rejected alternatives:

- A big-bang directory move. It creates too many simultaneous import, feature, and compatibility
  failures to localize safely.
- More root-level facades. They preserve the current nominal split and do not reduce compile-time
  ownership or dependency reachability.
- Macro-generated wrappers. They reduce visible lines without reducing operational complexity.

## Final ownership

### `trading-core`

Owns direction, fixed windows, event-contract semantics, reusable market facts, Alpha-facing
domain contracts, model-neutral probability types, numerical primitives, and frozen inference
protocols required by both runtime and research. It has no network, filesystem, SQLite, terminal,
or research dependency.

### `trading-infra`

Owns Binance and Polymarket transport, order-book streams, CSV/JSON storage, archives, process
locks, and the SQLite Settlement Kernel. It depends on `trading-core` only where domain contracts
are required.

### `trading-research`

Owns M0, M2, M3, M4, Path Risk, Cross-market and Microstructure datasets, training, calibration,
OOS evaluation, backtests, and reports. It depends on core and infra and is never reachable from
the realtime runtime crate.

### `trading-runtime`

Owns App orchestration, Liquidity Service, Crowd Entry, display, heartbeat, stream lifecycle,
paper observation, and Kernel task registration. It depends on core and infra and must not depend
on research.

### Root `trading_system`

Owns the realtime CLI, command ownership detection, and the one-release compatibility forwarding
of old research commands to the sibling `trading_research` binary. It contains no model training,
research reporting, Liquidity implementation, Crowd Entry implementation, or application state
engine.

## Migration order

1. Freeze current module reachability and fixed-output baselines with architecture tests.
2. Move shared domain contracts required by both runtime and research into `trading-core`.
3. Move M2/M3/M4 as the first complete research slice, followed by Path Risk and M0.
4. Move remaining research reports, Microstructure research, Cross-market research, and backtest
   ownership into `trading-research`.
5. Move Liquidity and exchange-facing runtime orchestration into `trading-runtime`.
6. Move Crowd Entry and App runtime ownership into `trading-runtime`.
7. Reduce root `trading_system` to realtime CLI and compatibility forwarding.
8. Consolidate shared logistic fitting, linear solving, probability reporting, and fixed-window OOS
   lifecycle after their callers share a crate boundary.
9. Remove transitional Settlement `Legacy` and `Shadow` lane modes from production types and
   configuration. Preserve historical readers and adapter-equivalence fixtures under test support.
10. Run a separate Clippy remediation phase, then release verification and the two-hour dry-run.

The Settlement cleanup applies only to Settlement lane ownership. Crowd Entry dual-shadow and
other explicitly named research comparisons remain research features.

## Compatibility strategy

- Existing public root paths may be temporarily re-exported only while a direct caller is migrated.
- A compatibility re-export must have an architecture test and a removal batch; it cannot become a
  second long-term API owner.
- Old research commands forwarded by `trading_system` must preserve arguments, stdin, stdout,
  stderr, signals, and exit code.
- Historical CSV/JSON/model readers remain available even after their writers move.
- No artifact or schema version is incremented for a source-only migration.

## Reduction and architecture gates

Every slice must satisfy all applicable gates:

- the migrated implementation no longer exists under the root owner;
- `trading-runtime` has no dependency or source reference to research;
- `trading-core` has no dependency on infra, runtime, research, network, SQLite, or terminal crates;
- realtime commands do not compile model training and research report implementations;
- production lines do not increase unless an explicit short-lived compatibility boundary is
  recorded and removed in a later named batch;
- fixed inputs for M2, M3, M4, Path Risk, Crowd Entry, and Settlement remain identical;
- CSV headers and field order, JSON bytes where frozen, SQLite schema, model identities, CLI output,
  and error text remain compatible.

The final release gates remain:

- production source at or below approximately 90,350 lines;
- realtime-dependent source reduced by at least 40% from the recovery baseline;
- complete workspace formatting, checks, tests, startup-script tests, and release builds pass;
- the final `trading_system` binary cannot reach research implementation code;
- a two-hour dry-run covers at least twelve complete ten-minute windows with no schema rotation,
  settlement backlog, recovery error, duplicate event, or probability-output drift.

## Testing and rollback

Each migration starts with a failing architecture test that names the old owner and expected new
owner. After the move, focused behavior and golden-output tests run before the full workspace suite.
Each vertical slice is an independent commit and can be reverted without reverting earlier slices.

No live process or formal trading is started during migration. If the final dry-run fails, stop the
new processes and revert only the failing slice. Code rollback never deletes newer runtime,
research, database, or model data.

## Explicit non-goals

- No retraining, recalibration, threshold change, or strategy redesign.
- No weakening of stale-data, feed-health, or release gates.
- No terminal redesign.
- No Clippy-driven numerical or allocation change before physical ownership is complete.
- No deletion of unique historical data or model artifacts.
