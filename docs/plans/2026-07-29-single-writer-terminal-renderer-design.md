# Single-Writer Terminal Renderer Design

## Goal

Keep the continuous left-to-right FBCD breathing sweep while preventing runtime,
Poly, heartbeat, startup-panel, and self-check output from overwriting the fixed
brand header.

## Root cause

The current dashboard has multiple terminal writers. `ui_start_brand_sweep`
forks a background shell that repeatedly saves the shared cursor, moves to rows
1-8, draws a frame, and restores the saved position. At the same time the
launcher and its Rust children write startup and runtime lines directly to the
same TTY.

Cursor state belongs to the terminal, not to an individual process. A sweep
frame can therefore save one process's cursor, another process can advance it,
and the sweep can then restore the stale position. The scroll region does not
make concurrent cursor save/restore safe. Starting the strategy before the
self-check rows finish increases the amount of visible interleaving, but it is
not the underlying defect.

## Chosen architecture

Use a strict single-writer dashboard wrapper for interactive top-level
`start_services.sh` sessions:

1. The top-level launcher detects an interactive terminal before printing any
   UI.
2. It re-executes itself under a small Python terminal renderer and marks the
   child session with an environment guard to prevent recursion.
3. The child launcher and every descendant service write stdout and stderr to
   one pipe instead of the TTY.
4. Only the renderer writes to the TTY. It owns the alternate screen, cursor,
   fixed header, breathing frames, scroll region, and runtime-line delivery.
5. The child launcher skips its old in-process brand animation because the
   renderer owns the brand.

The renderer serializes complete incoming lines between animation frames. It
may still use save/restore internally, but no other process can alter terminal
cursor state between those operations.

## Compatibility behavior

- Non-interactive execution, redirected output, `TERM=dumb`, and `NO_COLOR`
  keep the existing plain-text path and do not start the renderer.
- Parent research sessions keep their current redirected/background behavior;
  they do not create nested dashboards.
- `FBCD_DASHBOARD_CHILD=1` is the recursion/ownership guard.
- Existing semantic ANSI colors remain available by explicitly enabling color
  for the piped child only when the renderer is active.
- The launcher command line and exit status remain unchanged.

## Lifecycle and failure handling

- The renderer starts the child in its own process group.
- `SIGINT`, `SIGTERM`, and `SIGHUP` are forwarded to that group so the existing
  shell cleanup traps still stop liquidity, strategy, Poly, and cache workers.
- Renderer shutdown restores the full scroll region, normal attributes,
  visible cursor, and original screen exactly once.
- If Python or renderer startup is unavailable, the launcher falls back to the
  safe plain-text path without a continuous sweep instead of returning to the
  unsafe multi-writer animation.
- Child exit status is propagated unchanged.

## Testing

Tests must prove:

- interactive ownership is guarded and cannot recursively relaunch itself;
- the dashboard child suppresses the legacy background sweep;
- the renderer is the only process connected to the TTY in dashboard mode;
- incoming runtime lines are emitted as complete serialized records between
  animation frames;
- signals reach the child process group and cleanup restores the terminal;
- non-interactive/plain-text behavior remains available;
- shell syntax, renderer unit tests, launcher tests, and the full Rust suite
  pass.

## Behavior boundary

This is a terminal transport and rendering fix only. It does not change Alpha
decisions, ten-minute sampling or pricing, Poly probabilities, settlement
semantics, persistence, trace data, or CSV schemas.
