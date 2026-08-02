# Crowd Entry Terminal Events Design

## Goal

Replace raw internal Crowd Entry logs with a concise Chinese operational event stream that a human can read without confusing observations with registrations.

## Chosen Approach

Use append-only event lines rather than an ANSI fixed dashboard. This keeps first-Ctrl-C behavior simple and avoids shared terminal-renderer or cursor ownership. JSON remains available in persistent artifacts and is not appropriate as the primary terminal view.

## Event Vocabulary

- `[就绪]`: command is connected and ready to research.
- `[暂停]`: liquidity is not execution grade; no new sample is registered.
- `[恢复]`: liquidity returned to execution grade.
- `[登记]`: one zone/window forecast was frozen for ten-minute settlement.
- `[冲突]`: long and short scores are too close; display one line and do not register.
- `[翻转]`: the latest observed direction differs from the frozen first direction; update path only.
- `[退出]`: first Ctrl-C stopped only this command.

## Noise Control

Pause/resume lines are emitted only on execution-grade transitions. Conflict is emitted once per zone state, not once per snapshot and not once per side. Direction reversal is emitted only when the latest direction changes. Watching/path observations without a state change remain silent.

## Compatibility

This is a display/runtime-state change only. Scoring, zone planning, frozen forecast identity, CSV schemas, settlement semantics, output ownership, and process isolation remain unchanged.

