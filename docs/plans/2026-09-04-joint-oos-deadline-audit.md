# Joint OOS deadline audit — 2026-09-04

Scope: read-only inspection of `logs/ten_minute_joint_probability_future_oos_v1/joint_probability_oos_state_v1.json`.

- SHA-256: `dbac9bee495d60d36a265ac5e4b009819ee218b80ac0783033301e97cf04c613`
- Persisted predictions: **185**.
- Rows with `prediction_time_ms >= target_settlement_ms`: **0**.
- Historical state, metrics, and model artifacts were not modified.

This checks one timestamp invariant only. It does not establish feature availability at prediction time, independently verify when an outcome became known, rule out other leakage, or validate profitability. No claim of a complete causal audit is made.

The regression reproduced on a synthetic upstream event: a first observation after OOS initialization bypassed the deadline in the old admission condition. New admission now requires an open window and no attached settlement. Previously recorded predictions may still settle late.
