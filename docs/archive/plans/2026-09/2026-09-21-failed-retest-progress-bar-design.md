# Failed-Retest Independent Episode Progress Bar Design

## Decision

Add a third CLI progress bar named `事件链`. Its numerator is the number of distinct failed-retest episode IDs that have at least one successfully persisted ten-minute checkpoint settlement. Its denominator remains the research maturity target of 1,000 independent episodes.

## Why this count

One episode can emit several checkpoints (`ABSORPTION_CANDIDATE`, `RECLAIMED`, `RETESTING`, and `FAILED_RETEST`). Counting settled checkpoints would therefore count one market event several times and exaggerate dataset maturity. Counting only failed-retest terminals would instead make the bar represent a rare state rather than the available independent episode sample.

The CLI keeps `活跃`, `失败重测`, `突破`, and `待结算` beside the bar as operational/state counters. They do not change the progress numerator.

## Rendering

When the sidecar is enabled:

```text
事件链    [████░░░░░░░░░░░░░░░░░░░░░░░░] 142/1000 14.2% | 活跃4 | 失败重测7 | 突破3 | 待结算6
```

When it is disabled, the existing `事件链  未启用` line remains unchanged. The terminal block remains four lines, so refresh/clear behavior is unchanged.

## Invariants

- Deduplicate by `episode_id`, not `checkpoint_id`.
- Count only successful settlements already held by the authoritative V4 runtime ledger projection.
- Do not infer progress from triggers, rejections, active episodes, or pending checkpoints.
- Do not change V3 trigger logic, V4 transition logic, settlement deadlines, model thresholds, or persisted schemas.
