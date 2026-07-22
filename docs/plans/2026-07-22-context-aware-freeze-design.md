# Context-Aware Microstructure Freeze Design

## Goal

Freeze and validate microstructure candidates only inside the market session and
volatility regime where they were discovered. Prevent a condition discovered in
Europe or high volatility from being silently validated against US low-volatility
samples.

## Options Considered

1. Add `market_session` and `volatility_bucket` to the frozen signature.
   This is the selected approach because both fields already exist in v3 markout
   rows and discovery reports, so the change is explicit and reproducible.
2. Add a synthetic `regime_id`.
   This is more compact, but it introduces a new classifier and versioning problem
   before the underlying context behavior is established.
3. Keep coarse signatures and only stratify reports.
   This preserves sample size but repeats the current failure: discovery and
   frozen validation evaluate different conditions.

## Design

`CandidateSignature` and `FrozenMicrostructureCandidateConfig` gain required
`market_session` and `volatility_bucket` fields. Automatic discovery builds the
signature from normalized `market_session` and the existing volatility bucketing
function. Hashing and canonical serialization include both values.

The freeze state schema moves from `microstructure-freeze.v2` to v3. Runtime state
and report paths also move to v3 names. Old v2 state remains untouched and fails
closed if passed to the new loader, preventing historical broad candidates from
being mixed with context-aware candidates.

The configured candidate is versioned to v2 and starts a new forward-only
validation for `US + Low`, the context supported by the latest independent-window
analysis. Automatic Paper and Live registration remain disabled.

## Testing

- Verify identical盘口 conditions in different sessions/volatility buckets produce
  different metrics and hashes.
- Verify sample config loads the context fields and v3 paths.
- Verify v2 state is rejected by the v3 loader.
- Run focused freeze/config tests, the full test suite, and a read-only replay over
  completed two-hour windows.
