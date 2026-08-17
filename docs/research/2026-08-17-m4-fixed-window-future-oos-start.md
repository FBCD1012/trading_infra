# M4 Fixed-Window Future OOS Start Validation

## Scope

This validation starts the isolated M4 dual-head Future OOS recorder under the
retained fixed-window target. It is research-only, creates no trading signal, and
does not modify the existing M2/M3 Future OOS evidence.

## Frozen protocol

- Target: BTC price at `T0` versus BTC price at `T0+600s`.
- Heads: M2 Z plus 60-second momentum; M3 distance to strike.
- Model: `m4_dual_head_blended_model_v3.json`.
- Model artifact hash:
  `sha256:1920540be633e68996e7dec534b39781cbdac4acf028bc7e55b61327b3050ad8`.
- Source live-shadow identity:
  `sha256:10a4c67a8b2071ed23df0bdde6552397bcdcd268ed100e0e7b60424227d1b78a`.
- Future OOS start boundary: `1786952823842` milliseconds.
- Runtime output: `logs/ten_minute_m4_future_oos_v1`.

## Initialization command

```bash
bash scripts/start_ten_minute_m4_future_oos.sh \
  --binary target/release/trading_system \
  --source-dir logs/ten_minute_m2_future_oos_v2 \
  --model artifacts/research_runs/ten_minute_m4_recovery_v2_20260817_r2/m4_dual_head_blended_model_v3.json \
  --output-dir logs/ten_minute_m4_future_oos_v1 \
  --once
```

## Initial result

- Predictions: `0`.
- Settled rows: `0`.
- Pending rows: `0`.
- Complete paired events: `0`.
- Historical backfill: `0`.
- Initial blocker: `future_oos_events_not_available`.

Zero rows is the required initial result: all live-shadow predictions created before
the frozen start boundary were excluded. Metrics will appear only after new M2/M3
observations and their original ten-minute settlements arrive.
