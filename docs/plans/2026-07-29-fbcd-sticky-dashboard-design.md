# FBCD Sticky Dashboard Design

## Goal

Keep the `FBCD // EVENT HORIZON` ASCII identity fixed at the top of the terminal and continuously blinking while service logs scroll independently below it.

## Chosen approach

Use native terminal capabilities instead of a background redraw process:

- enter the terminal alternate screen for the service session;
- draw the existing scan-reveal animation in the fixed header area;
- render the settled FBCD wordmark with ANSI slow blink (`SGR 5`);
- set a DEC scrolling region below the eight-line header;
- allow the existing liquidity and strategy processes to write normally inside that lower region;
- restore the full scrolling region, attributes, cursor, and original screen on every exit path.

This avoids periodic cursor movement and prevents an animation worker from racing with realtime logs. If a terminal accepts the dashboard controls but does not visually implement `SGR 5`, the title remains fixed and bright rather than starting a risky software redraw fallback.

## Screen lifecycle

For an interactive color terminal:

1. Enter alternate screen mode with `CSI ?1049h`.
2. Clear only the alternate screen and move to its home position.
3. Hide the cursor while the existing scan-reveal frames run.
4. Draw the final eight-line ASCII brand with bright phosphor green plus slow blink.
5. Set the scrolling region to begin immediately below the brand.
6. Move the cursor into that region and restore cursor visibility.
7. Print build status, panels, self-checks, heartbeats, signals, settlements, and errors normally.
8. On cleanup, reset scrolling margins, disable blink, reset styling, show the cursor, and leave the alternate screen.

The scrolling-region lower bound is left at the terminal default so resizing can use the current terminal bottom without a fixed row count.

## Eligibility and fallback

Dashboard mode is enabled only when stdout is a real TTY, color is enabled, and `TERM` is not `dumb`. `FORCE_COLOR` on redirected output does not enable dashboard mode.

`NO_COLOR`, non-interactive output, `TERM=dumb`, and redirected logs retain the existing static pure-ASCII brand and emit no alternate-screen, clear-screen, cursor, scrolling-margin, or blink escapes.

A test-only force flag may exercise the escape sequence deterministically without changing production eligibility.

## Ownership

- `scripts/lib/terminal_ui.sh` owns dashboard eligibility, entry, fixed-header rendering, scrolling region setup, and restoration.
- `scripts/start_services.sh` enters the dashboard only for the top-level service session and relies on its existing cleanup trap for restoration.
- The strategy and liquidity child processes remain unaware of the dashboard and continue writing their existing output.

## Safety and behavior boundaries

- No background animation process or timer is introduced.
- No process stdout is redirected, buffered, reordered, or parsed.
- No strategy, data-quality, settlement, persistence, CSV, or heartbeat behavior changes.
- Parent sessions do not create a nested alternate screen.
- Restoration is idempotent and safe after partial startup.
- Full-screen clearing occurs only inside the alternate screen; the original terminal screen and scrollback are restored on exit.

## Verification

Tests must prove:

- dashboard entry emits alternate-screen, home/clear, blink, and scrolling-region sequences;
- dashboard restoration emits full-region reset, blink/style reset, cursor show, and alternate-screen exit;
- forced color on a non-TTY still remains static unless the explicit test-only dashboard flag is set;
- `NO_COLOR` contains no dashboard escapes;
- `start_services.sh` enters the dashboard after its cleanup trap is installed and restores it through cleanup;
- the existing ASCII brand, self-checks, startup commands, compact heartbeat text, and strategy behavior remain unchanged;
- shell syntax, startup integration tests, and the full Rust suite pass.
