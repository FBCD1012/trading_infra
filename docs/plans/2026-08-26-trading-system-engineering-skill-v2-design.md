# Trading System Engineering Skill V2 Design

## Goal

Update the personal `trading-system-engineering` skill to match the current Cargo workspace and preserve architectural, data, model, and runtime invariants during future changes, reducing the need for another large structural refactor.

## Structure

Keep `SKILL.md` short and automatically discoverable. It will define the workspace dependency direction, non-negotiable engineering invariants, a compact workflow, and task-based routing to focused references.

Retain the existing Alpha, Liquidity, Paper/Backtest, and Display/Runtime references, but update obsolete single-crate paths. Add:

- `references/code-quality.md`: ownership, module size, API design, duplication, configuration, and compatibility rules.
- `references/research-models.md`: M0/M2/M3/M4, Path Risk, Crowd Entry, frozen artifacts, calibration, Future OOS, and release gates.
- `references/runtime-oos.md`: producer ownership, health/freshness supervision, lock/process lifecycle, canonical runtime roots, and no-empty-polling rules.

## Safety And Scope

- Preserve implicit invocation and existing UI metadata.
- Do not encode trading thresholds or current fitted coefficients as permanent engineering rules.
- Do not grant permission to stop processes, delete data, retrain models, merge, or push.
- Preserve schemas and historical readers unless the user explicitly authorizes a protocol migration.
- Separate structural/display changes from strategy/model behavior changes.

## Validation

Use the current skill as the failing baseline: it lacks the four-crate workspace and current OOS/model lifecycle. After the update, run the bundled skill validator and targeted content audits for dependency direction, model governance, runtime freshness, workspace-wide verification, and discoverable references.
