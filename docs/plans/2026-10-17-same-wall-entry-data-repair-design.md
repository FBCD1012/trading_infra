# Same-wall process evidence and entry-plus-ten-minute data repair

## Objective

Recover causally valid same-wall lifecycle evidence without weakening market-data quality, and pair that evidence with the actual perpetual entry execution plus a fixed ten-minute holding label.

This repair is research-data infrastructure only. It must not change the live model, probability thresholds, wall algorithm, or trading behavior.

## Confirmed faults

1. The current process projector turns any rejected snapshot into a rejection of the entire three-minute window. A single transient `SOURCE_NOT_READY` frame can therefore discard otherwise valid wall episodes.
2. Legacy inline evidence uses a total point-count limit as an eligibility condition. That limit was an operational storage guard and must not decide whether already persisted evidence is semantically valid.
3. Existing process pairs use the fixed `T0+10m` settlement. They are not evidence for the distinct “actual entry execution + 600 seconds” target.

## Protocols

### `wall_process_projection.v2`

- Original evidence files remain immutable.
- Legacy inline evidence is streamed into the bounded projector after record identity and file-size validation. Total historical point count is no longer an eligibility reason.
- A rejected frame is an explicit causal barrier:
  - all active wall episodes are flushed before the barrier;
  - no wall identity, counter, or attribution may cross the barrier;
  - healthy evidence may begin a new segment only when source/run/config/quality identity remains unchanged and the total barrier duration is at most 2 seconds;
  - source restart, quality-epoch change, order inversion, or a barrier longer than 2 seconds still rejects the complete window.
- Output records barrier count, duration, and reason counts alongside existing exclusion counts.
- Window-edge coverage remains mandatory.

### `entry_wall_pair.v1`

- Decision time is `window_start + 181000ms`.
- Entry is the first committed BTCUSDT USD-M perpetual aggregate trade at or after the decision, within the existing 2-second tolerance.
- Settlement is the first committed aggregate trade at or after `entry_event_time + 600000ms`, also within 2 seconds.
- Entry and settlement persist aggregate-trade ID, event time, local receive time, price, tape generation, durable sequence, and source hash.
- The old `T0+10m` label is retained only in its original protocol and cannot be joined into this dataset.
- The frozen fixed-window joint probability may be retained as a descriptive comparator feature, but cannot be presented as a calibrated entry-plus-ten-minute baseline.

## Publication and fallback

- Rebuilt evidence and pairs publish to a new output directory and schema. Existing evidence, pairs, reports, and samples are never overwritten.
- Missing or invalid process evidence produces no wall residual row. It is never imputed as zero pressure.
- This repair only publishes an audit-ready training dataset and readiness report. Training or promotion requires a separate decision after sample/date coverage is known.

## Verification

- A single sub-two-second rejected frame splits wall histories and preserves valid episodes on both sides without stitching them.
- Multiple rejected frames whose elapsed barrier exceeds two seconds reject the window.
- Restart, quality-epoch change, reversed clocks, or sequence gaps remain hard failures.
- Legacy inline evidence above the former point cap replays successfully when structurally valid.
- Corrupt, oversized, or identity-mismatched evidence still fails closed.
- Entry and settlement references are the exact first qualifying committed trades, and `target_ms == entry_event_time + 600000`.
- A regression fixture proves the fixed-window and entry-plus-ten-minute labels cannot share protocol identity.

