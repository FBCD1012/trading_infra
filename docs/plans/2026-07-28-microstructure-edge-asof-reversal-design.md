# Microstructure Edge / As-Of Reversal Split Design

**Goal:** Separate retrospective realized-edge reporting from causal as-of reversal diagnostics so report generation time cannot be mistaken for signal time.

**Architecture:** Keep the current `microstructure-edge` calculation as a compatibility-preserving realized report, but label its timing explicitly. Add a research-only as-of reversal report that uses each row's `sample_time`, future settled horizons, and a baseline built only from observations completed before that signal. The watcher will write two independent compressed artifacts; Live Alpha and paper behavior remain unchanged.

**Tech Stack:** Rust, Clap CLI, serde JSON, existing V3 microstructure markout CSV, shell watcher, focused integration tests.

---

## Data Flow

```text
V3 markout CSV
  -> strict modern/context/execution filters
  -> realized_edge_report (post-settlement condition EV vs baseline)
  -> asof_reversal_signal_report (sample-time condition vs prior-only baseline)
  -> compressed research artifacts
```

The realized report remains a historical outcome report. The as-of report is the only output allowed to describe a signal's forward reversal tendency.

## As-Of Reversal Definition

For each eligible clustered sample at time `t`, compute one observation per available horizon `h` in `30/60/180/600` seconds. A reversal is positive when the directional side implied by the condition has a positive signed markout at `t+h` while the immediately preceding impulse had the opposite sign, using the existing `reversal_markout_bps` when available. Rows without a settled target horizon are excluded from that horizon, not silently treated as losses.

The report will include condition count, reversal count, reversal rate, prior-only baseline rate, uplift, and a block-bootstrap confidence interval. It will preserve flow state, CVD trend, depth pressure, session, volatility, VP position, and latency buckets for grouping.

## Baseline Rules

The as-of baseline may use only rows whose `actual_markout_time` is at or before the candidate's `sample_time`. If a matching prior context bucket has no sufficient history, the baseline is unavailable and the candidate remains diagnostic-only. Future rows from the same hour or report window must never enter the baseline.

## Compatibility and Outputs

- Existing `microstructure-edge` CLI and JSON shape remain readable.
- New report kind and timestamps distinguish `realized_edge_report` from `asof_reversal_signal_report`.
- The watcher writes `microstructure_realized_edge_*.json.gz` and `microstructure_asof_reversal_*.json.gz` through the existing compressed artifact path.
- No Alpha registry, Live Alpha, paper settlement, or order behavior changes.

## Validation

Tests must prove:

1. report finalization time is not used as signal time;
2. `CVD Up + ReverseCvd` implies a Down directional hypothesis;
3. a future same-hour row cannot affect an as-of baseline;
4. unsettled horizons are excluded;
5. watcher wiring emits both report types and remains shell-valid.
