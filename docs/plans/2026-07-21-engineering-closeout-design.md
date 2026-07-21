# Engineering Closeout Design

## Goal

Finish the infrastructure refactor without changing strategy behavior, research labels, settlement rules, or runtime configuration.

## Scope

1. Move generic CSV escaping and parsing from `app` into `storage::csv` so research code no longer depends on the runtime orchestration layer.
2. Add `storage::atomic_json` for same-directory temporary-file writes followed by atomic rename, then migrate duplicated pending/snapshot/freeze persistence.
3. Move the inline test modules from Polymarket context, state classifier, and liquidity engine into adjacent test files.
4. Verify formatting, compilation, Clippy, the complete test suite, and the final dependency direction.

## Boundaries

- CSV headers, schemas, row ordering, legacy rotation behavior, and file paths remain unchanged.
- JSON compact/pretty formatting remains selectable at each call site.
- Atomic JSON helpers create parent directories but do not add retry or locking policy.
- Test extraction preserves the original nested-module scope and `use super::*` access.
- No Alpha rule, probability threshold, markout window, payout, or live-registration behavior changes.

## Failure Handling

The storage helpers return contextual `anyhow::Result` errors to their existing callers. They do not swallow persistence failures or introduce background work. Runtime-specific SLO handling remains owned by the caller.

## Verification

- Focused storage tests cover CSV quoting/parsing and compact/pretty atomic JSON replacement.
- Existing module tests must retain their names and pass after extraction.
- `cargo fmt --check`, `cargo clippy --all-targets`, `cargo test`, and `git diff --check` must pass before closeout.
