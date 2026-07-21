# Polymarket Research Context Design

## Goal

Bind every newly written Alpha or microstructure research sample to the latest configured Polymarket target-price quote without changing live Alpha behavior.

## Architecture

The public Polymarket collector atomically maintains `logs/polymarket_latest_quotes_v1.json` in addition to its append-only probability tape. The strategy runtime reads that snapshot only when a research sample has been successfully written and appends one join row per sample and configured target to `logs/polymarket_research_context_v1.csv`.

The existing Alpha and microstructure v3 schemas remain unchanged. The sidecar join table uses `sample_id` and `observation_id`, allowing one sample to map to many target-price contracts without widening or rotating the source CSV files.

## As-Of Contract

A quote is formally available only when:

```text
quote.event_at_ms <= sample.sample_ts_ms
sample.sample_ts_ms - quote.event_at_ms <= max_quote_age_ms
```

The default maximum age is 2,000ms. Every target produces a row, including unavailable targets. Join status is one of `matched`, `no_quote`, `future_quote`, or `stale_quote`; unavailable numeric fields remain empty rather than becoming zero.

## Runtime Boundary

`start_clean_research.sh` starts the public Polymarket sidecar only when `polymarket.research_join_enabled` is true and at least one token is configured. It owns and stops that child together with the research services. Normal `start_services.sh` does not start the sidecar and the joined probability never enters Alpha selection, paper registration, or execution gates.

## Output

The join table records source kind, run/sample identifiers, Alpha rule metadata when applicable, target label/token, quote timestamps, quote age, bid, ask, midpoint, spread, and join status. Storage uses the existing schema rotation and compressed research budget policy.

## Validation

Tests cover strict no-lookahead matching, the 2-second boundary, missing/stale/future states, one-to-many target joins, atomic latest-snapshot output, sample ID propagation from both collectors, and research-only startup ownership.
