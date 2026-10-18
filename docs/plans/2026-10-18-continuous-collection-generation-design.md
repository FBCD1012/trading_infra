# Continuous Collection Automatic Generation Design

## Problem

The continuous collector writes to a fixed `continuous_depth_collection_v3` directory. Its persisted OOS identity includes the frozen model SHA-256 and collector build SHA-256. A compatible launcher rebuild can therefore reach a healthy market source and then fail with `OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY` when it opens the old directory. The strict identity check is correct; the fixed launcher path is not.

The October 18 failure is exactly this case: the frozen model remains `5ca31bea…`, while the saved collector build is `cce1c94d…` and the current build is `4d16e9f3…`. Existing samples are intact.

## Design

Each collector identity gets an immutable output generation under:

```text
logs/continuous_depth_collection_generations/<model-prefix>-<build-prefix>/
```

The release collector prints the generation key from the same identity function used when opening its OOS ledger. The launcher resolves this key before taking leases or starting market processes. Re-running the same build reuses the same generation; a changed model or collector build selects a new directory automatically. Explicit custom output directories remain authoritative.

A small atomic registry records the current report plus completed legacy/generation reports. The shock CLI may read this registry only as a display projection. It sums immutable training counters across unique reports but takes liveness, process evidence, entry-wall progress and pending state from the current generation. Readiness and sample admission continue to read the current generation report directly.

## Safety contracts

- Never edit, move, merge or delete old v1/v2/v3 samples.
- Never relax `OOS_IDENTITY_CHANGED_USE_NEW_DIRECTORY`.
- Never use cumulative display state as a quality or sample-admission input.
- Validate generation keys, registry schema, path count and report protocols.
- Publish the registry atomically and durably.
- Explicit `--output-dir` and custom environment paths keep their existing behavior.
- Startup failure before current-report readiness never starts the shock consumer.

## Verification

Tests must first reproduce a build change against the fixed v3 path. They then cover deterministic generation selection, same-build reuse, legacy preservation, registry aggregation, current-state projection, explicit-path preservation, start order and Ctrl-C cleanup. Focused Rust/Python tests, shell syntax, workspace check and release builds are required before a live isolated startup check.
