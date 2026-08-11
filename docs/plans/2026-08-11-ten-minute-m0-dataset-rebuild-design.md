# Ten-Minute M0 Dataset Rebuild Design

## Goal

Build a deterministic, auditable, research-only dataset from the main
settlement SQLite database and the existing microstructure tapes. The dataset
must separate a strict M0 core from optional pre-M0 order-book enrichment,
identify existing data defects explicitly, and support honest chronological
retraining without changing Paper or Live behavior.

## Current Evidence

The main settlement database contains far more records than the current M0 CSV,
but most records are repeated microstructure settlement tasks rather than
independent ten-minute outcomes. The read-only audit found:

- about 2.3 million settlement tasks in the main database;
- 4,789 raw ten-minute-pricing tasks at the audit point;
- 1,207 raw M0 tasks, consisting of 1,175 timely settled events, 31 late
  settlements, and one unsettled event;
- the current CSV and SQLite agree on the timely trainable M0 cohort;
- `realized_volatility_60s_bps`, `mlofi_l5`, and
  `cancel_execute_imbalance` are completely missing in the eligible M0 cohort;
- absorption and refill features have partial, time-dependent missingness;
- strictly aligned same-contract Polymarket readiness is zero;
- the rich depth-behavior v3 tapes currently cover only about one day.

The principal risk is therefore not a missing bulk label table. It is a mixture
of empty features, protocol/date-dependent feature availability, late labels,
and insufficient history for the new depth-behavior enhancement.

## Selected Architecture

Use a two-layer dataset.

### Core Layer

The core contains exactly one strict M0 observation per fixed wall-clock
ten-minute event. SQLite is the authoritative source for task identity, frozen
M0 context, evidence, and settlement state.

An event is admitted only when:

- the lane and payload protocol are the declared ten-minute-pricing versions;
- the target is exactly 600 seconds after the frozen window start;
- the sample is captured from zero through ten seconds after the window start;
- the task is acknowledged and has one consistent result and evidence record;
- settlement uses the declared first-post-boundary aggregate-trade protocol;
- the evidence is timely and its lag is no greater than 5,000 ms;
- context timestamps equal the sample timestamp;
- event identity, target, strike, and outcome are internally consistent;
- no other admitted M0 row exists for the event.

Late, unsettled, duplicate, incompatible, or inconsistent rows are written to
the rejection output rather than silently dropped.

### Microstructure Enhancement Layer

The enhancement layer uses only information whose event timestamp is less than
or equal to the M0 timestamp. It aggregates the preceding 5, 15, 30, 60, and
120 seconds from:

- `logs/depth_delta_tape_v3.csv`;
- `logs/depth_behavior_windows_v3.csv`;
- `logs/microstructure_state_samples_v4.csv`;
- matching SQLite microstructure identities for cross-checking when available.

The layer measures bid/ask pulling and refill, cancellation, addition and
execution quantities, cancellation/execution ratios, side asymmetry, churn,
vacuum, add-then-cancel and cancel-then-refill behavior, rapid execution,
suspected spoof-liquidity intensity, source coverage, event count, and final
source age.

Repeated SQLite horizon tasks sharing the same underlying observation are
deduplicated. Settlement outcomes from microstructure tasks are never used as
features.

## Snapshot And Reproducibility

Dataset construction opens a consistent read-only SQLite transaction and
freezes a source cutoff before extracting rows. Rows appended after that cutoff
cannot enter the current build.

The manifest records:

- dataset schema and protocol versions;
- source paths, sizes, modification times, and declared schema versions;
- SQLite task/result high-water marks and the build cutoff;
- accepted and rejected event ranges;
- output row counts and SHA-256 hashes;
- all quality-gate results.

Canonical sorting is by target timestamp, event identity, and sample identity.
The same source cutoff and inputs must produce byte-identical canonical outputs.

## Output Artifacts

Each build writes a new directory under
`artifacts/research_runs/ten_minute_m0_dataset_<run_id>/`:

- `core.csv`: flattened strict M0 identities, labels, eligible core features,
  explicit missingness, and data-health evidence;
- `microstructure.csv`: causal pre-M0 aggregates and coverage evidence;
- `joined.csv`: one-to-one core/enhancement join with enhancement availability;
- `rejected.csv`: record identity, source, stage, and exact rejection reasons;
- `audit.json`: counts, label balance, session/date coverage, feature coverage,
  time-causality checks, and quality gates;
- `manifest.json`: reproducibility identity and hashes.

Temporary files are written beside the final build and atomically finalized.
A failed build never replaces a previous valid dataset.

## Feature And Leakage Policy

Core identity includes event ID, source settlement ID, window start, M0 time,
target time, session, feature/protocol version, and source cutoff.

Labels include actual UP/DOWN, flat state, label source, evidence timestamp, and
lag. Settlement price may be retained as label audit evidence but is never
exposed to feature encoding.

Future-derived fields are prohibited from model features, including settlement
price, result, future MFE/MAE, post-M0 strike crossings, and all post-M0 path
summaries. MFE and MAE are cleared and strike-cross count is reset before core
feature extraction, matching runtime M0 semantics.

Missing values remain missing and receive explicit missingness indicators.
They are never converted to numeric zero. Completely missing features remain
visible in the audit but are ineligible for the trainable matrix. Polymarket
fields remain audited but are excluded while strict same-contract readiness is
zero.

## Data-Quality Gates

A dataset build fails publication when any of these conditions is present:

- duplicate admitted event identity;
- conflicting target, strike, or outcome for one event;
- any enhancement source timestamp after M0;
- unsupported schema or protocol mixing in admitted rows;
- SQLite and the settled markout CSV disagree for the same eligible settlement;
- non-finite labels or required numeric identity fields;
- output row counts or hashes do not verify after finalization.

Feature eligibility is evaluated using training-period inputs only. A feature
is blocked from training when it is constant, completely missing, lacks
adequate coverage across the three sessions, or appears primarily in a narrow
date/version interval. Daily and session missingness are always reported.
Outlier transforms are fitted on the training cohort only and then frozen for
later cohorts.

Outcome class balance is reported but never artificially balanced. No data
quality gate is weakened to manufacture a winning model.

## Training And Validation

The core dataset can be retrained immediately using the existing deterministic
candidate ladder and chronological 60/20/20 split. Candidate feature
eligibility and transforms are frozen from the first cohort. Selection uses
only the middle cohort.

Because the historical outcomes have already been examined during repeated
model work, the final historical 20% is labelled a historical chronological
holdout, not genuinely untouched sealed OOS. A frozen candidate must start a
new future-OOS cohort from the next eligible event and pass the existing event,
span, session, volatility, Brier, Log Loss, ECE, high-confidence, and bootstrap
gates before any stronger readiness label.

The enhancement challenger is not trained until at least 1,000 complete
enhanced events exist with acceptable session, date, and feature coverage. It
is compared against the core model only on the identical enhancement-eligible
event subset.

All outputs remain Research/Shadow. The work does not register a strategy,
change execution direction, or enable Paper or Live.

## Component Ownership

- `research`: SQLite/CSV dataset extraction, validation, aggregation, audit,
  deterministic writing, and training handoff;
- `features`: pure definitions for causal microstructure aggregates and core
  feature eligibility;
- `main/dispatch`: research CLI argument handling and concise result display;
- `config`: source paths and dataset-quality thresholds only when a setting is
  genuinely operator-tunable;
- `artifacts/research_runs`: immutable research outputs.

No business logic belongs in display or runtime orchestration modules.

## Failure Handling

- Missing optional enhancement sources produce an unavailable enhancement row
  and audit blocker without contaminating the core dataset.
- Missing or unreadable authoritative SQLite input fails the build.
- A live database append after the frozen cutoff is ignored until the next
  build.
- A source file changing during its read fails the affected build rather than
  mixing versions.
- Incompatible headers or schemas fail closed with the exact source and field.
- Training does not start unless core build and reconciliation gates pass.

## Test Strategy

Implementation follows test-driven development. Focused fixtures prove:

- admission of a valid acknowledged, timely M0 settlement;
- rejection of late, unsettled, duplicate, mismatched, and non-M0 records;
- strict separation of label-only and trainable fields;
- exclusion of every post-M0 depth or behavior event;
- correct boundary behavior for 5/15/30/60/120-second aggregates;
- correct pulling, refill, cancel, execute, churn, vacuum, rapid-execution, and
  spoof-liquidity aggregates;
- detection of constant, completely missing, session-sparse, and
  date/version-concentrated features;
- deterministic output ordering and hashes;
- stable output when SQLite receives rows after the frozen cutoff;
- byte-for-byte reconciliation with matching eligible CSV settlements;
- atomic preservation of the previous valid dataset after a failed build.

After focused tests, verification requires `cargo fmt --check`, the complete
test suite, a release build, and a real-data dry run to a new research output
directory.
