# Decouple Research Window Finalization Design

## Problem

`watch_microstructure_edge.sh` currently owns both realtime window scheduling and
all report finalization. With `WINDOW_HOURS=2`, `SLOT_HOURS=2`, and a 600-second
settlement delay, it waits until the next window has already started before it
advances the schedule. The report pipeline then adds more delay, especially the
72-hour as-of reversal report.

Historical report names confirm the consequence: the dominant distance between
two-hour window starts is 14,400 seconds, so the runtime collects one two-hour
research window and silently skips the next.

## Decision

Separate window scheduling from finalization with a small persistent filesystem
queue.

- The scheduler declares each two-hour window and continuously advances to the
  next slot at the previous window end.
- At window end it atomically writes one immutable job file containing the
  schedule seed, slot, offset, window bounds, and finalization time.
- A background worker recovers queued jobs after restart and waits until the
  600-second settlement delay has elapsed.
- The worker runs forward Edge, ten-minute governance, frozen validation, and
  Poly governance in order.
- The expensive as-of report runs as a separate single-instance background job.
  If another as-of job is still active, the new job is skipped with an explicit
  operational warning rather than blocking the core governance queue.
- Completed jobs move to a bounded completed directory; failed jobs move to a
  failed directory and do not terminate realtime scheduling.

Queue files are operational metadata, not market samples. Existing CSV and
compressed report schemas remain unchanged.

## Failure Handling

- Queue writes use temp-file plus rename.
- A job is moved from `queued` to `running` before execution.
- On startup, orphaned `running` jobs are returned to `queued`.
- Core report failure moves the job to `failed` and records the failing stage.
- As-of failure is isolated from core report completion.
- A PID lock prevents overlapping as-of processes.

## Compatibility

`RUN_ONCE=1` still declares one window, enqueues its finalization, and exits after
the job is queued. Existing environment variables and report paths are preserved.
The change does not modify pricing features, calibration, Alpha rules, paper/live
registration, or the fixed `+0.8/-1` event-contract payoff.

## Verification

- Source-level regression tests require persistent queue operations and
  single-instance as-of isolation.
- A short-clock integration test proves the second window begins without waiting
  for the first window's settlement/report task.
- Bash syntax checks cover both scheduler and worker paths.
- Existing script integration tests and the full Rust suite must remain green.
