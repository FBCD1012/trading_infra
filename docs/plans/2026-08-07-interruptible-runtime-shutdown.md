# Interruptible Runtime Shutdown Implementation Plan

**Goal:** Make the first Ctrl-C wake shell-owned maintenance and watcher waits promptly without changing force-exit semantics.

**Architecture:** `scripts/lib/process_tree.sh` owns a reusable one-second-slice wait. The watcher and cache refresher use it; the cache refresher handles shutdown signals as a normal exit.

## Task 1: Reproduce delayed Bash trap handling

- Add a process-level test to `tests/start_services_script.rs`.
- Start a Bash shell that traps TERM and calls the new helper for thirty seconds.
- Verify the test fails before the helper exists.

## Task 2: Implement interruptible waits

- Add `interruptible_sleep` to `scripts/lib/process_tree.sh`.
- Source the helper from `scripts/watch_microstructure_edge.sh` and replace its long schedule sleep.
- Replace the cache refresh sleep and trap expected shutdown signals in the background loop.
- Verify the focused regression and Bash syntax tests.

## Task 3: Merge and verify main

- Commit the shutdown fix on `codex/crowd-entry-identity-recovery`.
- Fast-forward local `main` to the feature branch while preserving untracked runtime artifacts.
- Run formatting, focused script tests, the full test suite, and a release build on `main`.
