# Repository Redundancy Hygiene Design

## Goal

Reduce verified repository and runtime redundancy without changing market-data ingestion, models, quality gates, data protocols, or active research evidence.

## Scope

This pass covers only recoverable or non-destructive work:

1. remove rebuildable Rust build output when no live process depends on its path;
2. retire a clean worktree whose branch is already fully merged;
3. bound the legacy Liquidity text log with compressed rotation;
4. generate a deterministic duplicate-artifact audit manifest without rewriting source artifacts;
5. move completed implementation plans into an indexed documentation archive.

The following remain read-only: active Raw Tape partitions, active CSV/JSONL inputs, settlement databases, model artifacts, archived worktree recovery snapshots, and any worktree containing local or unmerged work.

## Safety Contract

- Cleanup resolves exact paths before mutation and never accepts the repository root as a recursive deletion target.
- A live executable loaded from the main `target/` tree blocks build-cache removal.
- Log rotation runs only before the launcher starts a newly owned Liquidity process. A reused live Liquidity process does not rotate its open log.
- Rotation renames the closed active log first, compresses the renamed file, verifies gzip readability, and retains a fixed number of archives. The active path is recreated only by the launched process.
- Duplicate discovery groups files only after both byte length and SHA-256 match. It writes a report; it does not hard-link, clone, delete, or rewrite research artifacts.
- Worktree retirement requires all three facts at execution time: clean worktree, branch merged into `main`, and no registered live process using the checkout.
- Documentation moves preserve every document as a normal Git-tracked file and add an archive index.

## Components

### Bounded launcher log

Add a small shared shell helper under `scripts/lib/` and call it from `start_ten_minute_joint_live.sh` immediately before starting an owned Liquidity service. Defaults:

- rotate at 128 MiB;
- retain four gzip archives;
- allow environment overrides for operational tuning;
- fail startup rather than truncate or silently discard a log when rotation fails.

### Duplicate artifact audit

Add a read-only script that scans an explicitly supplied root, filters by a minimum byte size, hashes only same-sized candidates, and writes a stable TSV manifest. Each row records SHA-256, size, canonical path, duplicate path, and reclaimable bytes. Active runtime roots are excluded by default and can only be included explicitly.

### Documentation archive

Move completed design/implementation pairs dated through 2026-09-22 into `docs/archive/plans/2026-09/`. Keep current operational, architecture, research, and recent active plans in place. Add an index explaining that archived plans are historical evidence rather than current operating instructions.

### One-time cleanup

After code verification:

- archive/remove the clean merged `codex/shock-quality-view-v1` worktree and delete only that merged local branch;
- remove the main build cache only if no live process references a binary inside it;
- run the duplicate audit and preserve its manifest under `artifacts/data_quality/` without changing any source artifact.

## Verification

- Shell unit tests cover absent logs, threshold behavior, archive ordering, retention, gzip round-trip, paths with spaces, deterministic duplicate grouping, and active-root exclusions.
- Existing launcher architecture tests prove the Liquidity startup path remains supervised and fail-closed.
- `bash -n` validates changed shell files.
- `cargo test --workspace` verifies no runtime, research, CLI, or protocol behavior changed.
- Post-cleanup checks confirm the worktree/branch state, duplicate manifest, available disk space, and absence of modified active data files.

