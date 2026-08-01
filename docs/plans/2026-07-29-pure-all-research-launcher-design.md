# Pure All-Research Launcher Design

## Goal

Provide one operator command:

```bash
bash scripts/start_all_research.sh
```

It starts every research pipeline and never archives, moves, deletes, truncates,
or resets existing data.

## Boundary

`scripts/start_all_research.sh` is a thin public launcher. It parses only runtime
options such as config and bind address, then hands ownership to
`scripts/start_all_strategy_research.sh`, which already supervises:

- the real-time market and settlement runtime;
- ten-minute pricing research;
- Poly two-leg and cross-market probability research;
- Alpha context and Alpha paper research;
- microstructure, discovery, and frozen validation research.

Archiving remains a separate maintenance operation. It is not called by either
startup script. The previous combined archive-and-start entry is removed so it
cannot be run accidentally.

## Failure and shutdown

Launcher argument errors fail before starting anything. Runtime startup,
health-check, child supervision, and Ctrl-C cleanup remain owned by the existing
all-strategy supervisor.

## Verification

Tests require the public launcher to contain no archive command or archive
option, forward config and bind settings, and `exec` the existing all-strategy
owner. Bash syntax, focused launcher tests, and the complete Rust test suite
must pass.
