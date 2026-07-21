# Main And Config Module Split Design

## Goal

Reduce the size and mixed responsibilities of `src/main.rs` and `src/config.rs`
without changing command-line behavior, configuration compatibility, strategy
logic, default values, or research schemas.

## Constraints

- Preserve every Clap command, option, alias, default, and value enum.
- Preserve the public `trading_system::config::*` API through re-exports.
- Preserve every Serde field name, default function, and `Config::default()` value.
- Keep command dispatch behavior byte-for-byte equivalent where practical.
- Do not mix strategy changes, schema changes, or formatting redesign into the split.
- Work with the existing dirty worktree and never revert unrelated changes.

## Main Module Shape

`src/main.rs` becomes a thin binary entry point responsible for tracing setup,
CLI parsing, and dispatch invocation.

- `src/main/cli.rs`: Clap parser types and argument value enums.
- `src/main/dispatch.rs`: the existing command match and command execution.
- `src/main/tests.rs`: CLI parsing and helper regression tests.

This round deliberately keeps dispatch as one ownership-focused module. A later
change may split command families after the CLI surface is independently stable.

## Config Module Shape

`src/config.rs` remains the public facade and owns the aggregate `Config`, load,
and top-level default assembly.

- `src/config/polymarket.rs`: Polymarket and cross-market probability config.
- `src/config/research.rs`: storage, governance, replay, SLO, reports,
  microstructure sampling, and freeze config.
- `src/config/strategy.rs`: Alpha and market/feature strategy config.
- `src/config/alert.rs`: health, alert, runtime feed timing, and output paths.
- `src/config/tests.rs`: configuration compatibility and default tests.

The facade re-exports existing public types, so callers do not change imports.

## Verification

Run focused CLI and config tests after each extraction, then run formatting,
Clippy, the complete test suite, and `git diff --check`. Success means no CLI,
Serde, default-value, strategy, or schema behavior changed.
