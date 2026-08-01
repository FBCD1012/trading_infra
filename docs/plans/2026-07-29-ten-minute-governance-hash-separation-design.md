# Ten-Minute Governance Hash Separation Design

## Goal

Use a statistically defensible event count for the ten-minute GAM while allowing
research-governance thresholds to change without invalidating correctly collected
market samples.

## Thresholds

- Training: 600 independent ten-minute events.
- Training span: at least 120 hours.
- Training coverage: at least 120 independent events in each UTC session.
- Future validation: 300 independent events after the frozen model cutoff.
- Phase validation: at least 75 actionable independent events for each phase that
  is promoted to shadow actionability.

These thresholds target roughly five training events per effective GAM basis
coefficient while retaining multi-session and future-only evidence gates.

## Hash Ownership

`protocol_hash` becomes the data protocol hash. It includes only facts that change
the meaning of a recorded row:

- feature and context schema versions;
- feature version;
- event-contract payout and settlement source;
- sample phases and capture deadline;
- markout lag policy.

`governance_policy_hash` is stored separately in candidate state. It includes:

- training and future-validation thresholds;
- drift and FDR policy;
- candidate mining, nomination, review, and rejection policy;
- candidate-state and mining algorithm versions.

Changing governance policy does not invalidate raw sample or markout CSV rows.
An accumulating calibration state may adopt the new policy while preserving its
observations. A state that already froze bins, a fair model, or candidates must be
rebuilt from raw CSV under a new state artifact rather than silently reusing the
old frozen result.

## Migration

The active v4 CSV and pending JSON are migrated once from the legacy combined hash
to the new data-only hash. Row contents and timestamps are unchanged. A compressed
pre-migration archive is required before rewriting generated data.

## Verification

- Unit tests prove governance threshold changes do not alter the data protocol hash.
- Unit tests prove upstream sampling changes do alter the data protocol hash.
- Unit tests prove an accumulating state preserves observations across a governance
  change and a frozen state rejects that change.
- Config tests lock the 600/120h/120 and 300/75 defaults.
- Runtime verification confirms new samples and pending records share the new
  data protocol hash and old v4 samples remain countable.
