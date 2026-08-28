# E3R / R2L / SSE retirement and source archive

**Goal:** Retire the eleven user-selected rules from runtime and keep a recoverable source archive in one folder.

**Architecture:** Preserve historical AlphaRuleId variants, metadata, research readers, feature calculations and pending settlement handling. Remove rule implementations and runtime registration; reject retired IDs at effective configuration and decision selection boundaries. Keep R2S-HQ, R2S-ST-FAR, S2C-SHORT-OI-DEPTH-CVD and MSR-REV-LONG unchanged.

**Tech Stack:** Rust workspace, serde/YAML, SHA-256 archive manifest, Rust integration and unit tests.

## Scope approved by user

- Four E3R, five R2L, two SSE rules; archive includes original rule code, configuration and affected integration sources/tests.
- Archive directory: `docs/refactor/retired/2026-08-28-alpha-e3r-r2l-sse/`.
- Base: `41f219b0db06580d02ea10b4bc31b4ffefca5d8f`.
- Development: `codex/retire-alpha-archive`, isolated from dirty main and other worktrees.
- No model training/replacement, sample deletion/migration, process shutdown/restart, release binary replacement, merge or push.

## Alternatives and decision

Configuration-only disabling would allow stale configs to reactivate rules. Deleting historical IDs would break historical artifacts. Use source retirement plus an explicit runtime retired-ID guard while preserving historical schemas.

## Implementation sequence

1. Run baseline Alpha tests. Add retirement tests for all config stages, legacy enabled, registry, direct construction, stale candidates and historical IDs; observe expected failure.
2. Snapshot original source and tests with SHA-256 checksums. Verify exact copies before removing any rule source.
3. Remove eleven modules/factory branches; filter effective config, runtime catalog and selection. Preserve explicit-layer precedence and unknown-rule behavior.
4. Archive only dedicated retired-rule execution tests; keep general liquidity/ranking/schema tests runnable using explicit historical fixtures or supported rules. Add archive integrity tests.
5. Verify remaining rule tests, config/history/settlement/architecture tests and workspace fmt/check/test. Record actual results, not assumed completion.

## Acceptance and recovery

Retired rules never generate new runtime candidates, even with old configs. History still reads. Shared features and collectors are unchanged. Restore original sources from the archive (manifest records paths/hashes) and use the base commit for any additional dependency context. A rollback/re-enable requires a separate decision; do not overwrite newer unrelated files blindly. Changes do not affect already-running binaries until integrated and rebuilt.
