# Terminal Pulse UI Design

## Goal

Make the default paper-trading terminal feel alive and structured without turning it into a full-screen dashboard or obscuring logs.

## Visual Language

- Cyan: lifecycle and runtime labels.
- Green: ready, connected, execution-grade.
- Yellow: warming, degraded, waiting.
- Red: disconnected, stale, errors.
- Magenta: estimated liquidation-map changes.
- Bold white: prices and Alpha identifiers.

## Behavior

- Startup scripts use a shared ANSI helper and compact stage labels.
- Health waiting uses an in-place spinner only while no other process is writing output.
- Heartbeat and liquidation-map notices are styled by the Rust display layer.
- Alpha conclusions remain persistent and copyable.
- ANSI is enabled only on an interactive terminal. `NO_COLOR=1` or `TERM=dumb` returns plain text.
- No screen clearing, cursor takeover, or full-screen TUI is introduced.

## Boundaries

This is display-only. Strategy evaluation, Alpha grading, feeds, CSV output, and paper settlement remain unchanged.
