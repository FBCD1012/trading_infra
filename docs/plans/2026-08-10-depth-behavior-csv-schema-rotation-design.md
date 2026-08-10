# Depth Behavior CSV Schema Rotation Design

## Problem

`append_depth_behavior_window_csv` appends the current 21-column depth-lifecycle rows to any non-empty configured file without checking its header. A pre-upgrade `logs/depth_behavior_windows_v3.csv` can therefore retain its 13-column header while receiving 21-column rows. The resulting mixed-schema file is unsafe for research and can silently misalign downstream columns.

## Decision

Use the existing managed CSV writer with `CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch` for depth-behavior window output.

Before the first new row is written, the writer compares the existing first line with the current 21-column header. A mismatch moves the complete legacy file to a timestamped `.legacy.<timestamp>.csv` sibling, creates a new file with the current header, and appends only current-schema rows. A matching file continues to append normally.

## Boundaries

- Keep the configured path `logs/depth_behavior_windows_v3.csv` unchanged.
- Preserve all existing legacy rows through rotation; do not rewrite or reinterpret them.
- Reuse the existing file lock and CSV header policy rather than adding a second migration implementation.
- Change persistence behavior only. Do not change liquidity calculations, spoof classification, Alpha rules, probability output, Paper, or Live behavior.

## Failure Handling

If the existing file cannot be read or renamed, return an error and do not append a mixed-schema row. The caller retains the existing recorder error reporting behavior.

## Verification

Add a regression test that writes a 13-column legacy fixture, appends one current `DepthBehaviorWindowRow`, and verifies:

1. the configured path contains the exact 21-column header and one 21-column row;
2. a timestamped legacy sibling exists and retains the original fixture unchanged;
3. appending again to the matching current file does not rotate it a second time.

Run the focused liquidity test, then formatting and the complete Rust test suite. After rebuilding and restarting the research session, verify the live file header and new row widths agree.

