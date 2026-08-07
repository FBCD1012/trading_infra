# Settlement Startup Integrity Design

## Goal

Restore fast strategy startup and the recurring BTC order-book and Polymarket terminal output without deleting, moving, or rewriting the existing settlement database.

## Confirmed Root Cause

`SqliteSettlementStore::open` calls schema initialization for every connection. Schema initialization currently executes `PRAGMA quick_check` unconditionally. Runtime bootstrap opens the same database once for the settlement kernel and once for the settlement dispatcher, while the shell startup panel performs another independent integrity scan.

This was tolerable for a small database. The production database is now 11.85 GB, so synchronous integrity scans block bootstrap after `[RUNTIME]` and before `[SETTLEMENT]`, `[STRATEGY]`, `[MARKET]`, and the one-minute heartbeat that renders BTC and Poly state.

## Design

### Connection startup

Opening a settlement store will perform only bounded operational work:

- open SQLite;
- set the busy timeout;
- enable foreign keys and WAL;
- validate or migrate the schema version.

Schema creation and migration may run `quick_check` once because the database is new or has just changed. Reopening an unchanged database must not scan all database pages.

### Explicit integrity maintenance

Full integrity checking becomes an explicit store operation and CLI command. Operators can run it intentionally during maintenance. The command reports the database path and `quick_check` result and may take substantial time for a large database.

Startup diagnostics report `quick_check=deferred` rather than pretending a fresh full scan occurred. `deferred` is not a degraded runtime state; overdue, retryable, quarantined, unacknowledged, open, WAL, and schema failures remain visible independently.

### Shell startup panel

`start_services.sh` must not invoke Python `PRAGMA quick_check`. It will report `quick_check=deferred` and continue to show task health. The trace and explicit integrity-check commands remain visible.

### Data and strategy boundary

The existing 11.85 GB database remains untouched. No Alpha rule, probability calculation, liquidity gate, paper result, backtest behavior, persisted schema, BTC feed, or Poly feed changes.

## Error Handling

- Schema-version mismatches and migration failures still fail startup.
- SQLite open, WAL, or query failures still mark the startup panel degraded.
- The explicit integrity command exits non-zero if `quick_check` does not return `ok`.
- A deferred integrity scan is displayed honestly and does not block realtime startup.

## Tests

- Opening an existing schema does not invoke a full integrity scan.
- New or migrated schemas still receive post-change validation.
- Explicit integrity checking returns `ok` for a healthy database.
- CLI help exposes the maintenance command.
- Startup-script tests prove no hot-path `PRAGMA quick_check` remains and that the panel reports `deferred`.
- Focused settlement/CLI/startup tests pass, followed by formatting and the full Rust suite.
- A live restart must reach `[MARKET]` and emit a heartbeat containing BTC and Poly state.
