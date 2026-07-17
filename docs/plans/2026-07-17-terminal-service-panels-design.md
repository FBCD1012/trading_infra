# Terminal Service Panels Design

## Goal

Replace the repeated startup banners and long unstructured status lines with a
single session header and four compact service panels. The change is visual
only: strategy evaluation, market collection, paper testing, Polymarket joins,
and research persistence must keep their current behavior.

## Information Architecture

The startup view contains one session header followed by these panels:

1. `LIQUIDITY`: bind address, readiness, price, confidence, latency, and missing
   feeds.
2. `ALPHA`: runtime mode, live rule, window position, paper count, and research
   rule count.
3. `POLYMARKET`: sidecar state, 5m/15m directional consensus, XPA-10M research
   role, and strict as-of status.
4. `STORAGE`: Alpha context rows and compact relative output paths for markouts,
   probability signals, and pending settlements.

Repeated stage logos are removed from child launchers. Normal startup details
are rendered inside their owning panel instead of as independent log lines.

## Visual Rules

- Render one bordered panel per service with a stable width that adapts to the
  current terminal width and never falls below a readable minimum.
- Use consistent states: `READY`, `LIVE`, `WARMING`, `DEGRADED`, `ERROR`, and
  `WRITING`.
- Use color only for borders and state labels. Keep service data neutral so the
  meaningful state remains the strongest visual signal.
- Keep paths relative to the repository and put long paths on their own rows.
- Use ASCII borders when `NO_COLOR=1`, stdout is not a TTY, or the terminal is
  too limited for Unicode presentation.
- Do not continuously redraw panels. Startup emits the initial panels; runtime
  status changes continue through compact heartbeat, signal, and warning lines.

## Components

Extend `scripts/lib/terminal_ui.sh` with reusable helpers:

- `ui_session_header`: renders the single top-level session identity.
- `ui_panel`: renders a named panel from a list of rows.
- `ui_service_row`: formats a state and summary consistently.
- `ui_path_row`: shortens repository-local paths and wraps safely.

`scripts/start_clean_research.sh` owns the session header and research overview.
`scripts/start_services.sh` contributes Liquidity, Alpha, and Storage state.
`scripts/start_polymarket_probability.sh` stops rendering its own large logo and
prints only concise collector status when launched independently. Existing
standalone scripts retain a small header when no parent session is present.

## Output And Error Handling

Normal Rust `INFO` output remains suppressible through the existing launcher
log filter. `WARN` and `ERROR` output is never hidden. Panel rendering failures
must not stop service startup; all helpers fall back to plain one-line text.

No panel value is treated as a trading or data-readiness input. The terminal UI
only consumes values already calculated by the launchers and health endpoints.

## Verification

- Shell tests cover colored, no-color, Unicode, ASCII, narrow-terminal, and
  long-path output.
- Launcher tests verify one session header, one panel per service, and no
  repeated stage logos in a clean research launch.
- Existing script syntax and startup wiring tests continue to pass.
- Run the full Rust test suite, formatting checks, shell syntax checks, and a
  release build before completion.
