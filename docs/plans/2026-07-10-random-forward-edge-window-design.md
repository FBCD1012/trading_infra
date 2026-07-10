# Random Forward Edge Window Design

## Goal

Replace the periodic historical rescan in `watch_microstructure_edge.sh` with reproducible, non-overlapping, forward-only two-hour research windows. This remains research-only and does not change live Alpha or paper registration.

## Sampling Schedule

- A sampling slot starts every four hours from the monitor's initial launch anchor.
- Each slot receives a deterministic pseudo-random offset from 0 to 120 minutes.
- The observation window starts at `slot_start + offset` and lasts exactly two hours.
- The random seed and active schedule are persisted so a restart resumes the same planned window.
- If the process misses a complete planned window, it advances to the next future slot instead of backfilling historical data.

This schedule keeps windows non-overlapping while avoiding fixed wall-clock start times. Selection is made before observing future market behavior.

## Settlement And Reporting

The collector continues writing the normal microstructure CSV files. The monitor does not create a second market feed. After a window closes, it waits 600 seconds so the final event can receive its ten-minute markout, then runs the Edge report using only records whose `sample_time` is in `[window_start, window_end)`.

Each compressed JSON artifact records the schedule seed, slot start, random offset, window boundaries, settlement delay, finalization time, and the existing condition/baseline Edge report. Reports remain under `artifacts/research_runs/` and are gzip-compressed.

## Operational Safety

- The monitor checks the liquidity service health at the scheduled start. An unavailable collector causes the planned window to be skipped, not silently analyzed as valid realtime data.
- Waiting, collecting, and settlement phases print periodic heartbeat messages.
- Runtime schedule state is small control metadata and is stored separately from research output.
- Existing historical CLI options remain available for manual research, but the watch script no longer uses them.

## Validation

- Unit tests cover start-inclusive/end-exclusive filtering and schedule metadata.
- CLI tests cover explicit forward-window arguments.
- Script tests cover syntax and the four-hour slot, random offset, two-hour window, 600-second settlement delay, strict window arguments, state persistence, and gzip output.
- Full formatting and Rust tests run before completion.
