# Standalone Path-Shape Future OOS Design

## Goal

Run the validated raw Path-Shape candidate in its own terminal and persistent
future-OOS runtime. The existing M2-Z, M2-Z+momentum, and M3-distance unified
terminal remains unchanged. Path-Shape predicts only the remaining ten-minute
path distribution and never contributes an UP/DOWN vote or trading decision.

## Frozen Candidate

Initialization accepts the immutable Path-Shape candidate emitted by the
current structural sweep. It must satisfy all of the following:

- candidate kind is `shape`;
- candidate state is `collecting_oos`;
- candidate and model blockers are empty;
- candidate recipe is the declared Path-Shape feature recipe;
- candidate, model, and runtime are all `actionable=false`.

Path-Stable, Path-Pooled, calibrated Path-Shape, or any rejected candidate
fails initialization closed. The runtime freezes the exact candidate bytes,
candidate ID, model version, source identity, recipe, training cutoff, and
artifact hash. Restart never silently changes any of them.

## Command And Terminal

Add a dedicated one-command launcher:

```text
scripts/start_path_shape_oos.sh
```

The launcher uses a dedicated output directory and calls PathRisk-only CLI
operations under `ten-minute-path-risk`. On first launch it builds the release
binary when needed, initializes the frozen structural candidate, and records
the first eligible future boundary. Later launches validate and reuse the same
identity, then continue the update loop without duplicate predictions or
settlements.

The launcher does not call, source, restart, or modify the three-model unified
terminal, M2 future OOS, M2 live shadow, Alpha, Paper, Live, Crowd Entry, or
order execution.

## Strict Future Boundary

Initialization records the next complete wall-clock ten-minute window after
the initialization timestamp. An event is eligible only when:

- its window start is at or after that recorded boundary;
- its window start is strictly later than the model training cutoff;
- its anchor is causal and belongs to the fixed ten-minute settlement window.

The currently active window at initialization is excluded even if its model
observation has not occurred. Historical windows are never replayed or
backfilled.

## Prediction And Settlement Flow

The runtime reuses the existing fixed ten-minute PathRisk lifecycle and
settlement semantics. At 120 and 180 seconds it selects the latest causal,
high-quality, execution-grade `AggTradeLast` snapshot within the unchanged
freshness tolerance. It transforms the raw twelve PathRisk inputs using the
frozen Shape recipe, then predicts upper and lower excursion P50/P80/P95 plus
the unchanged auxiliary path outputs.

Predictions are immutable after creation. Settlement uses the existing fixed
boundary dataset row for the exact window, phase, and observation identity.
The runtime records actual maximum upper/lower excursion, extreme times, and
upper/lower quantile coverage. It does not derive or display terminal
direction, majority vote, hit/miss direction, position, or order instruction.

## Persistence And Compatibility

The new runtime has its own directory, lock, frozen artifact, identity, state,
append-only prediction and settlement CSV files, report, console log, and
dashboard cursor. Structural inference metadata is optional in the shared
PathRisk runtime identity so existing standard PathRisk OOS directories remain
readable and keep their original identity hashes.

The frozen structural candidate is stored separately from the existing
standard PathRisk training artifact. Runtime loading dispatches by the frozen
identity kind and verifies the byte hash before every update.

## Display

The standalone terminal remains compact and path-only:

- window start, fixed settlement target, and countdown;
- 120-second and 180-second lifecycle;
- upper and lower excursion P50/P80/P95 in bps;
- snapshot age and explicit non-evaluable reason;
- last fixed-boundary path settlement;
- cumulative upper/lower P50/P80/P95 coverage and rejection counts;
- `RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.

It never prints `P(UP)`, `P(DOWN)`, a directional majority, or a trade action.

## Failure And Restart Rules

- Artifact, recipe, candidate ID, model version, source, cutoff, or hash
  mismatch fails closed.
- A stale, missing, non-causal, or low-quality snapshot becomes explicitly
  non-evaluable after the existing grace period.
- Existing predictions and settlements cannot be overwritten.
- The launcher uses a single-instance lock and forwards stop signals.
- A transient update failure is logged and retried; an invalid frozen identity
  is not repeatedly reinitialized.
- Existing output directories are never reset or overwritten automatically.

## Verification

Tests first cover accepted and rejected structural candidates, exact Shape
feature transformation, strict post-initialization boundary exclusion,
120/180-second prediction, settlement coverage, frozen identity verification,
restart idempotence, parser and CLI behavior, standalone direction-neutral
rendering, launcher initialization and locking, and compatibility with the
existing standard PathRisk OOS runtime.

After focused tests, run formatting, the complete Rust suite, PathRisk Python
and shell tests, release build, production initialization, one update/status
smoke run, and a process check proving the standalone launcher is alive while
the existing three-model runtime remains untouched.
