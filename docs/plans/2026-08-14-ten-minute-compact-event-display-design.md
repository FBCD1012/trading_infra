# Ten-Minute Compact Event Display Design

## Goal

Replace the repeated verbose ten-minute terminal blocks with a compact live
status and one-time lifecycle announcements. The primary terminal must make it
immediately obvious when a prediction starts, when all available model outputs
are complete, what the 2-of-3 majority conclusion is, and how the fixed-boundary
result settled.

This is a display-only change. It does not modify model inference, frozen
probabilities, market-data gates, settlement, Alpha, Paper, Live, or any trading
behavior. Every output remains `RESEARCH ONLY` and non-actionable.

## Primary Display

Routine output is limited to two compact lines:

- the active window, target time, and settlement countdown;
- feed/background health and the research-only safety label.

The old ten-minute pricing probability details, EV fields, validation prose,
three per-model OOS metric rows, snapshot ages, and repeated backend summaries
are removed from the primary refresh path. They remain available in existing
state/report files and runtime logs.

## One-Time Lifecycle Announcements

The display emits append-only announcements when the state advances:

```text
[窗口开始] 09:50→10:00 | M2出数=09:52 | M3出数=09:53
[预测开始] M2-Z=UP 54.9% | M2+动量=UP 52.4% | M3=WAIT | 多数=UP 2:0
[预测完成] M2-Z=UP 54.9% | M2+动量=UP 52.4% | M3=DOWN 56.1% | 多数=UP 2:1
[结果结算] 实际=UP | M2-Z=HIT | M2+动量=HIT | M3=MISS | lag=94ms
```

`预测开始` is emitted when the first frozen probability appears for the active
window. `预测完成` is emitted once every candidate has reached a terminal
prediction-stage state: predicted or explicitly not evaluable. A candidate
that is not yet due is shown as `WAIT`; a rejected candidate is shown as
`不可评估(<reason>)`.

The majority uses only models with frozen probabilities. Each model votes for
`UP` when `P(UP)>0.5`, `DOWN` when `P(UP)<0.5`, and `中性` at exactly 0.5. The
announcement shows the vote count. A tie is reported as `多数=分歧`; missing or
not-evaluable candidates never cast a vote. No probability averaging or new
ensemble model is introduced.

## Deduplication And Restart

Each announcement has a stable semantic key:

- window: event ID plus window start;
- prediction start: event ID plus the first frozen prediction identities;
- prediction complete: event ID plus all terminal candidate identities;
- settlement: event ID plus settlement timestamp.

The foreground display keeps the last emitted keys for its session and seeds
them from the current state at startup. This prevents an unchanged state file,
OOS report refresh, or five-second shadow heartbeat from printing the same
announcement repeatedly. Starting the display in the middle of a live window
prints one compact current snapshot, then only future transitions.

## Ownership And Data Flow

`scripts/lib/ten_minute_m2_dashboard.py` owns compact formatting and derives a
machine-readable event key alongside each human-readable line.
`scripts/start_ten_minute_pricing_display.sh` owns polling, session-local
deduplication, and emission. It continues to start and supervise the existing
background research runtime without changing its data flow.

The renderer reads only the existing live-shadow state and future-OOS report.
No new market-data file, model artifact, or persistent trading state is added.

## Failure Handling

- Missing state prints one short waiting/health line.
- Stale state is shown on the health line without repeating research details.
- A stale or missing candidate snapshot is announced once as not evaluable.
- Renderer failure prints one concise error and does not stop collectors.
- Settlement remains fixed-boundary only; no latest-price fallback is shown.

## Verification

Tests cover:

- compact routine output excludes OOS and old verbose pricing fields;
- window, prediction-start, prediction-complete, and settlement announcements;
- 2-of-3 majority, ties, neutral votes, WAIT, and not-evaluable candidates;
- stable event keys and no repeated emission after unrelated file updates;
- startup in a partially completed window;
- shell syntax and the public one-command launcher contract;
- existing live-shadow lifecycle and settlement tests remain unchanged.

Final validation uses synthetic renderer fixtures and a live-state smoke render.

## Verification Evidence (2026-08-14)

- `cargo fmt --all -- --check` and Bash syntax checks passed.
- All 9 Python renderer tests passed, including compact output, majority/tie
  behavior, not-evaluable candidates, stable lifecycle keys, and separate CLI
  modes.
- All 69 launcher/runtime contract tests and all 6 live-shadow lifecycle tests
  passed.
- The complete `cargo test` suite passed with no failures; the pre-existing
  large local-cache research cases remained explicitly ignored.
- Two independent `--mode events` renders against the production live-shadow
  state were byte-identical. A production `--mode status` render contained
  exactly the window/countdown line and the health/safety line.
- A public-launcher TTY smoke run reused the production release binary and live
  state on an isolated test port. Startup printed one current prediction
  conclusion. Repeated one-second polling never repeated that prediction; only
  the deliberately shortened six-second two-line heartbeat appeared. The
  production default remains 60 seconds.
- Ctrl-C released the isolated session lock and listener. Model inference,
  frozen probabilities, fixed-boundary settlement, Alpha, Paper, and Live logic
  were not changed.
