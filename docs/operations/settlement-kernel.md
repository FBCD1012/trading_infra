# Settlement Kernel Operations

The settlement kernel is an in-process infrastructure layer shared by all six
settlement lanes. It owns durable task registration, first-post-boundary
AggTrade selection, lateness classification, result persistence, retry,
acknowledgement, health, and trace history. Business modules still own sampling,
row formatting, notifications, and domain-state updates.

## Control plane

The default database is `logs/settlement_control_v1.sqlite3`. SQLite also uses
the adjacent `-wal` and `-shm` files while the runtime is open. The startup
`SETTLEMENT` panel prints:

- database path and open state;
- `journal_mode` and `quick_check`;
- every lane's ownership mode;
- pending, overdue, retry, quarantined, and unacknowledged counts;
- a trace command example.

The six lanes are:

```text
ten_minute_pricing
poly_two_leg
cross_market_probability
alpha_context
alpha_paper
microstructure
```

Each lane has one explicit mode in `config.yaml`:

- `legacy`: the old in-memory/pending-file path owns settlement and output;
- `shadow`: both paths run, legacy owns official output, and compatibility is
  recorded in SQLite;
- `kernel`: SQLite tasks and adapters own settlement and official output.

Defaults remain `legacy`. Changing a mode requires a runtime restart.

## Safe cutover

Cut over one lane at a time:

1. Back up the settlement database and the lane's official CSV.
2. Set the lane to `shadow` and restart.
3. Wait for a representative set of timely and late settlements.
4. Confirm no unmatched shadow comparisons.
5. Set only that lane to `kernel` and restart.
6. Confirm trace completion, zero unexpected health counts, and unchanged CSV
   schema/statistics.
7. Run `daily-report` to archive the migrated lane's stale pending file.

Do not advance a lane with mismatches, quarantine, persistent retry, or
unacknowledged results.

## Trace and shadow inspection

Query by settlement ID:

```bash
cargo run -- settlement-trace --id alpha_paper:<signal_id>
cargo run -- settlement-trace --id microstructure:<observation_id>:600
```

Query by trace ID and return JSON:

```bash
cargo run -- settlement-trace --id <trace_id> --json
```

A healthy timely trace progresses through registration, arming, due,
resolution, delivery, and acknowledgement. A late observation includes
`invalid_late`; it must never be converted into a synthetic loss.

Inspect unmatched shadow comparisons:

```bash
sqlite3 logs/settlement_control_v1.sqlite3 \
  "select lane, settlement_id, diff_json, compared_at_ms
   from settlement_shadow_comparisons
   where matched = 0
   order by compared_at_ms desc;"
```

## Health and recovery

Run:

```bash
cargo run -- daily-report
```

The report exposes:

```text
pending=<n> overdue=<n> retry=<n> quarantined=<n> unacked=<n> degraded=<bool>
```

It separately reports `legacy_pending` while any lane remains in `legacy` or
`shadow`.

- `overdue`: verify market-data continuity and boundary AggTrades.
- `retry`: fix the sink/storage error; the stored result is retried without
  resolving the payload again.
- `quarantined`: inspect the trace and adapter version before manual action.
- `unacked`: verify the official sink and restart; delivery is idempotent.

Never edit task/result rows directly. Preserve the database and use trace
evidence for diagnosis.

## Backup

For a live database, use SQLite's online backup:

```bash
mkdir -p artifacts/backups
sqlite3 logs/settlement_control_v1.sqlite3 \
  ".backup 'artifacts/backups/settlement-control.sqlite3'"
```

Do not copy only the main database file while ignoring live WAL state. Back up
official CSV outputs at the same checkpoint.

## Legacy pending archival

`daily-report` considers only the six configured pending paths. It archives a
path only when its lane is already `kernel`.

The archive process:

1. copies explicit files to `artifacts/runtime_resets/<run_id>/`;
2. byte-verifies each copy;
3. creates and reads back `legacy-pending.tar.gz`;
4. writes `archive-event.json`;
5. removes the original files.

Directories, glob expressions, duplicate paths, unknown files, and
`legacy/shadow` lanes are rejected or left untouched. If archive creation or
verification fails, original pending files remain.

## Rollback

1. Stop the strategy runtime.
2. Back up the current SQLite database and official outputs.
3. Change the affected lane from `kernel` to `shadow` (preferred) or `legacy`.
4. Read `archive-event.json` for the exact original pending path.
5. Restore only that lane's verified copy from the runtime-reset directory.
6. Restart and inspect the lane's output, trace, and shadow comparison.

Do not restore a broad directory and do not restore another lane's pending
file. Keep the kernel database available for audit even after rollback.
