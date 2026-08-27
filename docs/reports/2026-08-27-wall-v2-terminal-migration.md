# Wall V2 checkpoint: live terminal and confirmation migration

Date: 2026-08-27. Branch: `codex/liquidity-wall-v2`.
Previous checkpoint: `ea5b51b`.

## Implemented

- The supported live liquidity terminal now renders the Wall V2 snapshot and
  lifecycle-event streams. It shows non-equidistant topology ranges, continuous
  BPS distances, relative wall size, matched trades, estimated cancellation,
  refill, attribution state, source freshness, sequence continuity, disk pause
  state and structured evidence.
- The terminal contains no spoof or absorption score. Confirmed wall projection
  is recomputed from the current V2 snapshot and is never pinned across stale,
  unresolved, unavailable or consumed states.
- Same-side `SuspectedSpoof` evidence vetoes confirmation only after the V2
  protocol reports complete, fresh evidence. Pending or stale evidence remains
  neutral.
- Live `json-stream` emits Wall V2 lifecycle events. The separate latency stream
  retains the non-wall V1 latency event transport.
- Historical V1 `high_signal`, `pinned_high_signal` and `signal_age_ms` fields
  remain deserializable but the runtime no longer generates them.
- Alpha and Market Structure regression fixtures now provide Wall V2 evidence
  when testing confirmed liquidity or strict spoof behaviour. V1 wall labels are
  explicitly treated as historical data, not current execution evidence.

## Compatibility boundary

The `/v1/liquidity` market snapshot remains available in this checkpoint because
current consumers still use its non-wall facts: price, volatility, trade flow,
latency and market context. Retaining that transport does not reactivate V1 wall
detection: live V1 wall collections and high-signal fields remain empty.

The one-shot text command does not start the incremental wall lifecycle engine,
so it prints market context and explicitly directs the operator to live watch
mode instead of fabricating a wall result.

## Safety

This is presentation and protocol migration only. It does not train a model,
change a probability formula, alter a model artifact, start a live process or
enable trading. Wall V2 remains `RESEARCH ONLY | NO TRADE`.

## Verification

- `cargo fmt --all --check` and `git diff --check` passed.
- `cargo check --workspace --all-targets` passed.
- `cargo test -p trading-runtime --all-targets`: 688 runtime tests and 5 Wall V2
  terminal integration tests passed.
- `cargo test -p trading_system`: all root-package suites passed, including 158
  architecture-boundary tests, 59 Alpha tests, 10 Market Structure tests and 16
  liquidity integration tests.

Review was performed locally in the current session, without a sub-agent, per
the user's explicit request.

## Remaining work

- Task 11: deterministic 1000-level replay and P95/P99 processing benchmarks.
- Task 12: full workspace and launcher regression, release build and at least two
  hours of research-only dry-run covering 12 complete ten-minute windows.
- Before collecting permanent V2 partitions, verify free disk is above the
  configured 15 GiB protection floor.
