# Continuous-State Generation Binding Design

## Problem

The continuous-state launcher defaults to the legacy
`logs/continuous_depth_collection_v3/continuous_depth` directory and passes its
parent as an explicit collector `--output-dir`. An explicit directory bypasses
the collector launcher's model/build generation resolver. After the collector
binary changes, the frozen identity in the legacy directory no longer matches
the current build and startup fails with
`OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY`.

## Selected Design

When `--collection` is not supplied, the outer launcher asks the frozen
collector binary for its current `model-<sha>-build-<sha>` generation key using
the exact `producer_model.json` that collection mode will use. It then binds
collection, canonical inbox, source ownership checks, and the OOS consumer to:

```text
logs/continuous_depth_collection_generations/<generation-key>/continuous_depth
```

The resolved path is fixed for the lifetime of the launcher. The inner launcher
still receives an explicit output directory, but it is now the verified current
generation rather than a legacy alias. Existing v1/v2/v3 and prior generation
directories remain immutable.

An explicit `--collection` remains an operator/debug override and is never
silently redirected. Invalid generation output, a missing binary/artifact, or a
generation identity mismatch fails before any source process starts.

## Alternatives Rejected

- Let the inner launcher choose a generation and discover it afterward: this
  creates a race between source startup and consumer path binding.
- Rename the legacy directory to v4: this only postpones the next build identity
  conflict.

## Verification

- A launcher test proves the default path is resolved from the real collector
  identity and is used consistently by source, evidence sidecar, and OOS.
- A launcher test proves explicit `--collection` remains unchanged.
- Invalid generation keys fail closed before any child is started.
- Existing ownership, readiness, signal, and shutdown tests remain green.

No model probability, quality gate, sample, settlement, or historical directory
is modified by this change.
