# M0 And Calibration Worktree Integration Design

## Scope

Integrate the useful code that still exists only in the calibration and M0
worktrees into `codex/crowd-entry-v6-2-provisional-calibration`, while preserving
all newer M2/M3 shadow, compact display, settlement, and crowd-entry behavior.
Consolidate completed worktrees only after their tracked changes and untracked
research artifacts are accounted for.

## Decisions

The calibration worktree contains one narrow compatibility fix: accept compact
UTC timestamps with fractional seconds in the joint-path dataset. It is committed
as a standalone change with its existing focused regression test, then brought
into the integration branch.

The M0 worktree contains 56 unique commits and roughly 21,000 lines of cohesive
research functionality. Preserve that history with a merge rather than replaying
56 cherry-picks. Resolve the six predicted conflict hunks by retaining both sides:
the current branch remains authoritative for existing CLI, dispatch, module, and
test registrations, while M0 registrations are added alongside them. M0 remains
research governed and does not become actionable or live merely because its code
is integrated.

## Artifact handling

Git cannot merge untracked research artifacts. Before removing any dirty
worktree, copy or archive its unique artifacts without overwriting current files:

- four identity-recovery risk reports missing from the active artifact tree;
- M0 compact-depth archive and failed staging evidence under
  `artifacts/research_streams`.

Verify copied file hashes or archive readability before deleting a source
worktree. Existing active artifacts are never replaced.

## Alternatives rejected

- Leave M0 isolated: avoids immediate conflict resolution but keeps a tested,
  cohesive model pipeline outside the main development line and makes later
  integration harder.
- Cherry-pick all M0 commits: preserves a linear history but repeats conflict
  resolution across dozens of commits and increases omission risk.
- Merge every worktree blindly: would conflate untracked runtime artifacts with
  code and could discard the uncommitted calibration fix.

## Verification

Run the calibration timestamp regression, M0 feature/dataset/inference/training/
validation/Lead5m suites, current M2/M3 shadow and startup-script suites, Bash
syntax checks, formatting, and the complete Rust test suite in the integration
worktree. After merging into the active branch, repeat formatting, the shadow
single-instance regression, and the complete suite before cleaning worktrees.

