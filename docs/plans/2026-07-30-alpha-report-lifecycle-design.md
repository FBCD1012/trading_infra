# Alpha Report Lifecycle Design

## Problem

The live Alpha research watcher compresses each JSON report immediately after it
is written. The report has not yet become historical, so the terminal labels a
newly-created artifact as an archive and makes its most useful form unavailable
for direct inspection.

## Decision

Treat a report as current until a newer report has been successfully created.
Keep the newest report as plain JSON. When a later report succeeds, compress
only the previous current report. On a clean watcher exit, compress the final
current report.

## Scope

- Applies only to `scripts/test_alpha_strategies.sh` report artifacts.
- Does not alter report contents, scheduling, research inputs, settlement, or
  retention of existing compressed reports.
- The normal per-report terminal path does not print an archive message.

## State and failure behavior

The watcher holds one shell variable containing the current JSON path. It is
updated only after `alpha-context-edge` succeeds and the JSON file exists.
If a report command fails, no current report is compressed. On shutdown, the
cleanup handler makes one best-effort compression attempt for the current
report, then exits with the original status.

## Verification

Script tests must prove that the first successful report is not compressed,
the next successful report compresses its predecessor, and cleanup compresses
the final current report. Existing script syntax and Rust test suites remain
green.
