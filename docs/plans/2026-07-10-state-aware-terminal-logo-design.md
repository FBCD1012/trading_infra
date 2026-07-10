# State-Aware Terminal Logo Design

## Goal

Make the terminal UI show a distinct compact ASCII logo for the system's current operating state, so startup, warmup, ready, live, research, paper, and degraded states are visually distinguishable without changing strategy behavior.

## Scope

The first version is terminal-only. It extends `scripts/lib/terminal_ui.sh` and the existing startup scripts. Telegram messages, CSV files, research JSON, and Alpha decisions keep their current schemas and behavior.

## Design

Introduce `ui_logo(state)` with a stable state vocabulary:

- `startup`: process is launching
- `warmup`: feeds or strategy inputs are warming up
- `ready`: market data is execution-grade and available
- `live`: realtime Alpha evaluation is active
- `research`: a forward research window is collecting
- `paper`: paper/event-contract observation is active
- `degraded`: a feed, latency, or service condition is not healthy

Each logo is a small two-line ASCII mark plus a state label. The function reuses `terminal_ui_enabled`, so color is optional and `NO_COLOR=1` remains plain text. Unknown states fall back to the existing neutral logo rather than failing startup.

Startup scripts call the state-specific logo at their existing stage boundaries. Runtime heartbeat lines keep their current cadence and content; only the initial state logo is added or updated at meaningful transitions to avoid terminal spam.

## Error Handling

Logo rendering is best-effort shell output. It never controls service readiness, Alpha registration, paper settlement, or research sampling. Invalid state names use the neutral logo.

## Verification

Shell tests cover every supported state, plain mode, colored mode, and unknown-state fallback. Existing startup script syntax and output tests must remain green.

