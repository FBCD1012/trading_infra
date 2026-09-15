# Retire Runtime Research Forwarding

**Goal:** Retire implicit subprocess forwarding without removing research functionality.

**Approved design:** Runtime help is local. Research commands sent to Runtime exit with code 2 and an explicit `trading_research <command>` migration hint. No subprocess is started. Research and runtime/operations keep their own dispatch. Historical data and current processes are unchanged.

**Architecture:** Preserve command ownership metadata for diagnostics. Keep the separate research binary and feature gate. Do not remove historical data readers or root library compatibility surfaces.

**Tech stack:** Rust, Clap, Bash, process integration tests.

## Implementation sequence

1. Replace forwarding assertions in `tests/research_cli_split.rs` with migration, isolated-runtime help and no-subprocess tests; run to observe failure.
2. Remove forwarding from `src/main.rs`, add ownership-based rejection including `help <research-command>`, retain native runtime help.
3. Migrate research CLI integration tests and launcher binary defaults/overrides. Check complete research session build ordering.
4. Update README and script contracts; verify focused CLI, launcher and architecture tests, formatting and workspace compilation as feasible.

## Safety and acceptance

- No release build replacement, process restart, data mutation, merge or push.
- Preserve all unrelated existing worktree changes.
- Runtime help succeeds when no sibling research binary exists; even when a sibling exists it must never be launched.
- Old research invocations fail with code 2 and migration guidance; unknown commands remain Clap errors.
- Direct research help and runtime subcommand help retain behavior.
- Record any incomplete wider regression checks honestly.
