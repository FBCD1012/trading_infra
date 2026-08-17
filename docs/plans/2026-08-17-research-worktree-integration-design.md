# Research Worktree Integration Design

## Objective

Consolidate the completed Crowd Entry/Path-Shape base, fixed-window M4, isolated
M3 calibration, and committed Dynamic Path features into one verified branch,
then fast-forward local `main` without losing untracked research artifacts or an
unfinished Dynamic Path test draft.

## Branch Topology

`main` at `06f9646` is the common root. The Crowd Entry and Path-Shape
worktrees both point to `b340616`, so they represent one identical 165-commit
base and must not be merged twice.

Three branches fork from `b340616`:

- `codex/ten-minute-m4-unified`: 54 additional fixed-window M4 commits;
- `codex/m3-v3-calibration`: 16 additional isolated M3 calibration commits;
- `codex/dynamic-path-v2`: 3 committed Dynamic Path feature commits.

The M4 branch is the integration branch because it already contains the shared
base, has passed the complete repository suite, and contains the largest
verified continuation.

## Integration Order

Merge `codex/m3-v3-calibration` into the M4 branch first. Resolve only genuine
overlap in the CLI, dispatch, M2 module exports, and tests while preserving both
the M3 calibration commands and the fixed-window M4 commands. Then merge
`codex/dynamic-path-v2`; preserve its committed causal feature module and test.

Do not add `tests/ten_minute_dynamic_path_model.rs`. It is an untracked draft
whose referenced immediate-scale model does not exist. Leave it untouched in
the Dynamic Path worktree.

## Data And Worktree Safety

All untracked artifact directories in the main worktree are user-owned and
must remain untouched. Do not delete or clean any worktree before its branch is
contained in the integrated tip and its status is clean. Keep the Dynamic Path
worktree because it owns the untracked draft. The duplicate clean Path-Shape
and Crowd Entry worktrees may be removed only after `main` contains `b340616`
and final verification passes.

## Verification And Main Update

After each merge, run its focused tests. After both merges, run formatting,
M2/M3/M4/Dynamic Path focused tests, and `cargo test --all-targets --quiet`.
Only an all-green result may advance local `main` by fast-forward. No live or
paper strategy setting is enabled by this integration; all added probability
work remains research-only and fail-closed according to its existing gates.
