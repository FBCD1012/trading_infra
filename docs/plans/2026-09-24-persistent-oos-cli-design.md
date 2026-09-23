# Persistent Shock OOS CLI Design

## Goal

Keep the existing multi-lane Shock OOS terminal display visible from startup through feed warmup, degradation, recovery, and collection without admitting low-quality samples.

## Current Problem

The launcher currently treats `oos_should_run` as both a data-quality decision and a process-lifecycle decision. While the supervisor is warming up or blocked, the launcher stops `shock_candidate_oos`. Because that binary owns the multi-lane renderer, the useful counters disappear and the launcher replaces them with verbose gate text.

## Design

Start `shock_candidate_oos` once after the liquidity endpoint and health supervisor are available. Keep it alive for the launcher lifetime. The existing `--supervisor-status-path` admission check remains authoritative: when the supervisor is not `COLLECTING`, the OOS binary renders persisted counters and supervisor state but does not admit, trigger, or settle new samples.

The launcher continues supervising the five-feed producer and the health supervisor. If the supervisor process exits, the OOS process remains alive but its status file becomes stale and its internal fail-closed admission rejects new work. The launcher restarts the supervisor with bounded backoff. If the OOS process itself exits, the launcher restarts it with bounded backoff without changing the quality gate.

## Terminal Contract

- The terminal is owned by `shock_candidate_oos` after startup.
- The existing multi-lane output remains visible: trade baseline, Wall joint, V6 OOS, historical reference, event state, and market spinner.
- Warmup or degraded state appears only in the renderer's compact runtime-status row.
- The launcher prints only lifecycle transitions such as process start, restart, and fatal failure; it does not render a competing gate line.

## Safety Invariants

- No weakening of five-feed, execution-grade, Wall readiness, freshness, or recovery-stability checks.
- No backfill of windows observed while admission was closed.
- Raw Tape continues independently.
- A missing, stale, or wrong-session supervisor status remains fail-closed.
- One Ctrl-C stops OOS, supervisor, and launcher-owned producers in the existing order.

## Verification

- Contract test proves the launcher starts OOS independently of `oos_should_run` and no longer stops it for a closed gate.
- Contract test proves the supervisor status path is still passed to the OOS binary.
- Shell syntax, focused Rust tests, workspace checks, and release builds must pass.
