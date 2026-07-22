# Depth Tape Async Recorder Design

## Goal

Remove depth-tape filesystem writes from the liquidity engine event loop while
preserving the existing depth delta calculations, behavior windows, CSV schema,
paths, retention, and research semantics.

## Git Safety

`artifacts/schema_archives/` is generated local research storage. Ignore the
whole directory so compressed archives, manifests, and checksums cannot be
accidentally included in source commits. Existing source and plan files remain
visible to Git.

## Architecture

Add a liquidity-owned `DepthTapeRecorder`. The engine computes `DepthDeltaTapeRow`
and `DepthBehaviorWindowRow` exactly as it does today, then submits both vectors
to a bounded non-blocking channel. A dedicated blocking worker batches queued
messages and calls the existing CSV append functions.

The recorder belongs to `liquidity`, not `app`, so the market-data layer does not
depend on runtime orchestration. Existing path locks remain the final authority
for writer/rotation exclusion.

## Backpressure And Failure Handling

- The event loop uses `try_send` and never waits for disk I/O.
- A full or disconnected queue increments dropped batch and row counters.
- The worker emits `depth_tape_recorder` SLO drops for queue loss and write loss.
- Repeated warnings are aggregated instead of logging once per row.
- Shutdown sends a terminal command, drains queued rows, flushes drop SLO, and
  joins the worker.

Storage maintenance remains asynchronous. It is scheduled only after recorder
submission and continues to use the managed path locks, so rotation cannot race
an active append.

## Compatibility

No strategy, feature, sampling, CSV, config, or public liquidity API changes are
allowed. The only observable difference is lower event-loop blocking and new
SLO evidence when the recorder cannot keep up.

## Verification

Tests cover successful asynchronous persistence, shutdown drain, and bounded
queue drop accounting. Existing liquidity and microstructure tests protect row
content and headers. Full formatting, Clippy, and Cargo tests remain required.
