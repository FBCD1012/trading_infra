# Retire M4 Post-Pair Design

## Objective

Retire the experimental M4 Post-Pair ten-minute model because its sealed
holdout results did not beat the fixed `P(UP)=0.5` baseline. Preserve the
original fixed-window M4, M2, and M3 research paths unchanged.

## Scope

Remove only the Post-Pair implementation introduced for the `T*`-anchored
target:

- the `train-post-pair`, `post-pair-status`, and `shadow` CLI surfaces;
- the Post-Pair dataset, model, training, and shadow-state modules;
- the dedicated launcher and its tests;
- Post-Pair-specific implementation plans.

Keep the original M4 fixed-window implementation, whose strike is the BTC
price at `T0` and whose target is `T0+600s`. Keep M2, M3, their historical
samples, and their launch paths unchanged.

## Data Preservation

Before removing generated Post-Pair runtime directories, archive them beneath
`artifacts/runtime_resets/<run_id>/` as a compressed tarball. Verify the archive
can be listed and read before deleting the uncompressed runtime directories.
The historical training audit remains in the repository and receives a clear
retirement notice so the failed experiment cannot be mistaken for an active
model.

## Compatibility

No compatibility alias is required because the Post-Pair model never passed
release gates and remained `RESEARCH ONLY / NO TRADE / actionable=false`.
Removing its commands must not alter existing fixed-window M4 commands,
schemas, artifacts, or output directories.

## Verification

Tests must first prove the retired commands and launcher are absent while the
fixed-window M4 CLI remains available. After the focused tests pass, run format
checks and the full repository test suite. Report explicitly that this change
removes only an unsuccessful research experiment and does not change live,
paper, M2, M3, or fixed-window M4 strategy behavior.
