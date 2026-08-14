# M2 Shadow Single-Instance Design

## Problem

`start_ten_minute_m2_shadow.sh` currently serializes each Rust update through the
short-lived state-file lock, but it does not serialize the shell launcher itself.
Several launcher loops can therefore stay alive indefinitely, compete every five
seconds, and flood the runtime logs with lock failures. A launcher left behind in
a removed worktree also retries a binary path that no longer exists.

## Decision

Add a separate lifetime lock for the shadow launcher. The lock is acquired after
argument and input validation, remains owned for the entire launcher process, and
is released only by the owning process on exit. A second live launcher exits with
status 78 and a single concise message; it never takes over or terminates the
existing owner.

Teach the all-strategy supervisor to treat status 78 as a permanent ownership or
configuration condition for the current session. It disables only the M2/M3
shadow child while leaving liquidity, sampling, future OOS, and other research
services running. Transient nonzero exits continue to restart after the existing
delay.

## Lock location and ownership

The default lock is `${M2_OUTPUT_DIR}/m2_shadow_runtime_v1.lock`, with
`M2_SHADOW_RUNTIME_LOCK_DIR` available for isolated tests and deployments. It is
intentionally distinct from `m2_live_shadow_state_v1.lock`, which protects one
atomic state update rather than the launcher lifetime.

The existing `single_instance.sh` helper verifies a live owner by PID and expected
command, recovers stale lock directories, and only lets the recorded owner remove
the lock. Signal cleanup first stops the active child and then releases the lock.

## Alternatives considered

- Kill the current duplicate processes only: fixes today's symptom but allows the
  next manual or stale launcher to recreate it.
- Let the newest launcher take over: unsafe because opening a display or running a
  helper could terminate the unified research backend's healthy shadow child.
- Fail closed on a live owner: selected because it preserves the existing writer
  and makes ownership explicit without touching model or historical data.

## Verification

- A shell regression test starts one holding launcher, proves a second invocation
  exits 78 without invoking the model binary, then proves the lock is released and
  a later one-shot invocation succeeds.
- A supervisor contract test proves M2 shadow status 78 is disabled rather than
  restarted, while transient failures still use the shared restart policy.
- Focused tests and the full Rust test suite must pass before integration.
- Runtime cleanup terminates only the two verified orphan launcher trees, restarts
  the all-strategy shadow child once under the new lock, and verifies one remaining
  owner, healthy feeds, advancing output, and no new collision or missing-binary
  log lines.

