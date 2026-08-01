# FBCD Breathing Sweep Design

## Goal

Replace the fixed header's terminal-native blink with a restrained, continuously moving phosphor highlight that travels from left to right across the FBCD identity without making the whole wordmark pulse or flicker.

## Visual behavior

- Keep the existing eight-row fixed header and row-10 log region.
- Animate the five-row ASCII FBCD wordmark and `FBCD // EVENT HORIZON` brand line.
- Keep `ALPHA + SETTLEMENT CONTROL SYSTEM` static in muted green.
- Move a soft highlight band continuously from left to right with no pause between passes.
- Complete one pass in approximately seven seconds at eight frames per second.
- Use a broad ten-to-twelve-column gradient with four restrained green intensity levels.
- Never use white, hard on/off transitions, or ANSI blink attributes.
- Wrap the highlight smoothly so a new band enters from the left as the previous band exits on the right.

The intended impression is a slow phosphor scan or breathing field, not a heartbeat, warning light, or loading spinner.

## Architecture

`scripts/lib/terminal_ui.sh` remains the sole owner of the dashboard lifecycle. After the existing scan-reveal intro and scrolling-region activation, it starts one lightweight background renderer for the header.

The renderer:

1. derives a colored frame from the immutable ASCII brand lines and a moving horizontal phase;
2. positions the cursor at the terminal home row without clearing the screen;
3. renders only the fixed header rows;
4. packages cursor save, header update, and cursor restore into one terminal write per frame;
5. sleeps for the configured frame interval and advances the phase.

The renderer never writes inside the row-10 log region, clears the terminal, consumes child output, redirects stdout, or changes strategy/service behavior. A single frame remains small enough to be emitted as one shell `printf`, reducing the opportunity for service logs to interleave with a header update.

## Lifecycle and safety

- Dashboard mode remains limited to a real interactive, color-capable, non-`dumb` terminal.
- A test-only force flag may exercise deterministic frames without a TTY.
- The main shell records exactly one renderer PID and refuses duplicate starts.
- `ui_restore_terminal` stops and waits for the renderer before resetting margins, attributes, cursor visibility, and alternate-screen mode.
- Cleanup remains idempotent after partial startup or repeated calls.
- The renderer does not install or replace service signal traps.
- If the renderer cannot be started, the final header remains visible as static bright/muted green and the service continues.
- `NO_COLOR`, redirected output, parent sessions, and non-interactive commands retain the current static pure-ASCII fallback with no animation or dashboard control sequences.

## Rendering model

The brand is rendered character by character only inside the six animated rows. Each non-space character selects one of four 256-color phosphor greens from its horizontal distance to the moving highlight center:

- peak: bright phosphor green;
- inner shoulder: clear green;
- outer shoulder: muted green;
- background: dark gray-green.

Spaces remain unstyled. The subtitle row uses one muted style for the entire row. The highlight phase includes off-canvas positions so entry and exit remain gradual rather than snapping at the logo edges.

## Configuration

Production defaults are deliberately narrow:

- sweep duration: about seven seconds;
- frame interval: about 125 milliseconds;
- band width: about twelve columns.

Optional environment overrides may exist for deterministic tests and personal tuning, but no runtime config file or strategy setting is added.

## Verification

Tests must prove:

- the final dashboard output contains no ANSI slow-blink sequence;
- deterministic frames place the bright peak farther right as phase advances;
- the subtitle remains static and muted;
- the renderer starts at most once and records a PID;
- terminal restoration stops the renderer before leaving the alternate screen;
- repeated restoration remains safe;
- static and redirected fallbacks contain no dashboard, cursor, animation, or blink escapes;
- the cleanup trap is installed before dashboard entry;
- shell syntax, focused startup integration tests, and the complete Rust test suite pass.

## Behavior boundary

This is a display-only change. It does not alter Alpha decisions, pricing, settlement, persistence, trace output, heartbeat data, CSV schemas, market feeds, or child-process log content.
