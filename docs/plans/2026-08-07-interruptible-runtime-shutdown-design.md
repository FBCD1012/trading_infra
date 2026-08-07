# Interruptible Runtime Shutdown Design

## Problem

The all-strategy launcher sends `TERM` to the microstructure watcher shell and waits up to fifty seconds. The watcher can be blocked in a child `sleep` for up to the five-minute heartbeat. Bash defers its signal trap while waiting for that child, so the watcher misses the graceful deadline and is killed. The module-cache loop has the same shape and exits with an expected signal status that Bash prints as `Terminated: 15`.

## Decision

Keep the existing first-signal graceful shutdown and second-signal force-exit contract. Add a shared integer-second interruptible sleep helper that sleeps in at most one-second slices. Use it in the watcher schedule wait and module-cache loop so a signal trap runs within one second even when the configured interval is much longer.

The cache loop installs local `INT`, `TERM`, and `HUP` traps that exit successfully. Expected shutdown therefore remains quiet and is not reported as a crashed background job.

The parent launchers continue to request all child stops before waiting. Rust recorder drain budgets, strategy behavior, research scheduling, and the emergency second-Ctrl-C process-tree kill remain unchanged.

## Verification

- A process-level regression test starts a trapped Bash shell in a nominal thirty-second wait, sends `TERM` only to the shell PID, and requires it to exit within two seconds.
- Script contract tests require both long-wait callers to use the shared helper and require the cache loop to trap shutdown signals.
- Bash syntax checks and the existing launcher suite must pass before merge.

