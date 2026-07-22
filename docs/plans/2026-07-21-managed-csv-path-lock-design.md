# Managed CSV Path Lock Design

## Goal

Prevent a managed CSV append from racing with background rotation while keeping gzip and storage-budget scans off the market-data hot path.

## Problem

`append_csv_row` opens and appends to the active path while `StorageMaintenance` may concurrently rename that same path to a numbered archive. On Unix, an already-open file descriptor continues writing to the renamed file. If gzip reads and removes that archive concurrently, the appended row can be omitted from the compressed output or written to an unlinked file.

## Chosen Design

Use one process-local mutex per normalized file path.

- CSV header inspection, legacy rotation, open, header write, and row write run under the path lock.
- Managed size rotation acquires the same path lock for metadata inspection, numbered archive shifting, and active-file rename.
- The lock is released immediately after rename.
- gzip and storage-budget enforcement remain outside the path lock and execute in the existing blocking worker.
- Lock poisoning becomes an explicit error; it is not silently ignored.

The lock registry is process-local because the current writer and maintenance worker live in one process. Cross-process writers remain unsupported and must not target the same active CSV.

## Scope

The shared lock is applied to the unified CSV writer used by microstructure sample and markout files, and to `rotate_compressed_if_needed`. Existing schemas, retention settings, strategy behavior, Paper, and Live registration remain unchanged.

## Verification

- A held path lock must block both CSV append and managed rotation.
- After release, rotation archives the old row and a following append creates a new active file.
- The compressed archive and active CSV must each contain exactly their expected row.
- Existing storage, microstructure sample, and full project tests must continue to pass.
