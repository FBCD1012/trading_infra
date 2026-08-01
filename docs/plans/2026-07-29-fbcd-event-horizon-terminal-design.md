# FBCD Event Horizon Terminal Design

## Goal

Turn the service startup and runtime terminal into a coherent retro-future flight console branded `FBCD // EVENT HORIZON`, while preserving operational clarity and all existing strategy behavior.

## Brand lockup

The visual mark is a fixed, pure-ASCII slanted `FBCD` wordmark. It is embedded in the repository so startup never depends on FIGlet or another installed package.

```text
    ______ ____  ______ ____
   / ____// __ )/ ____// __ \
  / /_   / __  / /    / / / /
 / __/  / /_/ / /___ / /_/ /
/_/    /_____/\____/ /_____/

        // EVENT HORIZON
   ALPHA + SETTLEMENT CONTROL SYSTEM
```

The brand block uses ASCII characters only. It has no Unicode frame and does not clear terminal history.

## Startup motion

Interactive terminals play one startup sequence:

1. Reserve the brand block area.
2. Reveal the ASCII wordmark from left to right in several short scan frames.
3. Raise the wordmark from dim green to bright phosphor green, then settle it to the normal brand color.
4. Present a compact self-check block for market feed, Alpha core, settlement core, and trace system.

Self-check results must be derived from actual startup state:

- market feed is `LINKED` only after the configured liquidity health check succeeds;
- Alpha is `ARMED` only after its process is running;
- settlement reports the state found by the existing SQLite control-plane inspection;
- trace is `ENABLED` only when the built CLI exposes the trace command;
- `--no-wait` reports a waiting/bypassed feed state rather than a false success.

Animation should add no more than roughly 1.5 seconds beyond real build and health-check time. Cursor visibility must be restored after normal completion, error, Ctrl+C, or termination.

Non-interactive output, `NO_COLOR`, and `TERM=dumb` skip cursor animation and delays. They emit the complete static ASCII brand and plain-text self-check lines exactly once.

## Palette

Use a restrained 256-color phosphor palette with basic ANSI fallbacks where required:

- bright phosphor green: brand reveal and decisive successful events;
- normal phosphor green: stable brand, live state, and healthy key status;
- muted gray-green: borders, metadata, ages, ordinary labels, and informational text;
- low-saturation amber: building, waiting, warmup, degradation, unavailable sources, and candidates;
- red: actual errors, stale critical data, losses, and blocked startup;

Blue, cyan, and purple are removed from the normal startup/runtime palette. Bold is reserved for the brand and high-priority outcomes rather than applied to every colored token. Color never carries meaning alone; labels remain understandable with color disabled.

## Components and ownership

- `scripts/lib/terminal_ui.sh` owns palette constants, static brand rendering, scan animation, terminal restoration, and self-check row formatting.
- `scripts/start_services.sh` supplies real startup states and invokes the brand/self-check sequence once.
- `src/app/display.rs` maps existing runtime semantic tokens onto the same phosphor/amber/red palette.
- Existing startup panels remain operational but adopt the muted palette. The one-minute compact heartbeat format remains unchanged.

No Alpha, market classification, data ingestion, settlement calculation, persistence, CSV schema, or heartbeat frequency changes are permitted.

## Failure handling

- Never clear the full terminal.
- Never leave the cursor hidden.
- Never print `READY`, `LINKED`, `ARMED`, or `ENABLED` without the corresponding observed state.
- Errors remain visible after the animation and do not get overwritten by later frames.
- Unsupported terminals fall back to static plain ASCII rather than partial escape sequences.

## Verification

Tests must cover:

- pure-ASCII brand output and the exact `FBCD // EVENT HORIZON` identity;
- no animation escapes or delays in `NO_COLOR`/non-interactive output;
- phosphor, amber, and red semantic mappings;
- terminal restoration in service cleanup;
- real-state self-check mapping, including `--no-wait` and degraded settlement;
- unchanged heartbeat text and unchanged service-start commands;
- shell syntax, focused Rust display tests, startup-script tests, and the full Rust suite.
