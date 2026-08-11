# Lead5m Future OOS Validation Design

## Goal

Determine whether the raw M0 active-leg Polymarket quote contains stable,
strictly prospective information about the exact fixed ten-minute BTC outcome.
This phase validates a signal channel. It does not fit a probability model,
enable Paper or Live, or modify the existing Internal, Poly, Crowd Entry, or
Alpha strategy paths.

## Current Evidence

The immutable `lead5m_real_20260812_v2` dataset admitted 841 exact-window
events. Its 153-event historical holdout produced:

- active-quote Brier `0.248971` versus the fixed `0.250000` baseline;
- active-quote Log Loss `0.692652` versus `0.693147`;
- active-quote AUC `0.583933`;
- one-hour block-bootstrap Brier-improvement interval
  `[-0.014416, 0.016608]`;
- one-hour block-bootstrap Log-Loss-improvement interval
  `[-0.033105, 0.034143]`;
- one-hour block-bootstrap AUC interval `[0.509332, 0.663217]`.

The probability-score improvements are not statistically established. The AUC
suggests possible ranking information, but it did not replicate in the earlier
selection cohort (`0.496810`) and varied materially by UTC session. Therefore
the historical holdout is a hypothesis source only. It must not be reused for
training, threshold selection, or prospective claims.

## Chosen Approach

Add an independent, restart-safe Lead5m future-OOS updater and read-only
monitor. Reuse the existing Poly two-leg markout stream and its archive-aware
loader. Do not start another exchange or Polymarket collector.

This is preferred over updating the main settlement kernel because the signal
has not yet earned runtime coupling. It is preferred over manual dataset
rebuilds because the updater can freeze identity, enforce a strict future
boundary, deduplicate events, and publish one reproducible report.

## Ownership And Data Flow

The research layer owns admission, scoring, state, and reports. The CLI owns
manual update and display. An optional script may poll the updater, but it does
not own calculations or collect market data.

```text
existing Poly two-leg samples and T+600 markouts
                    |
                    v
archive-aware exact-window loader
                    |
                    v
Lead5m future admission and idempotent state update
                    |
          +---------+---------+
          |                   |
          v                   v
append-only event CSV   atomic state/report JSON
                                  |
                                  v
                         read-only Lead5m CLI
```

## Frozen Identity

Initialization creates a state with an immutable identity containing:

- schema and validation protocol versions;
- the reference Lead5m dataset ID, manifest hash, core CSV hash, and source
  protocol identity;
- initialization time as `frozen_at_ms`;
- active-leg probability semantics;
- exact ten-minute window and T+600 aggregate-trade settlement semantics;
- M0 capture limit, maximum quote age, maximum spread, and timeliness limit;
- fixed baseline probability learned only from the reference training cohort;
- frozen volatility boundaries learned only from reference training data;
- bootstrap method, block size, iterations, and seed;
- every sample, coverage, calibration, and release threshold.

Only signals strictly later than `frozen_at_ms` are eligible. Initialization
does not backfill events between the historical artifact cutoff and the time the
new state is created. Any identity change requires a new state and output
namespace; an existing state is never silently migrated or reset.

## Admission Rules

An event is admitted only when all conditions hold:

1. the sample is the M0 observation for an exact 600-second wall-clock event;
2. the signal, quote, and target are strictly after the frozen boundary where
   applicable;
3. the event window, target timestamp, settlement protocol, and outcome agree;
4. settlement uses the first post-boundary aggregate trade and is timely;
5. active-leg probability is finite and in `[0, 1]`;
6. quote age and spread satisfy the frozen limits;
7. the row has the frozen source and feature protocol identity;
8. the event identity has not already been consumed.

Later phases, unresolved or flat outcomes, late settlements, future quotes,
stale or wide quotes, target mismatches, and protocol mismatches are retained
as named rejection counts but never scored. Duplicate input is idempotent;
conflicting duplicate identity fails closed.

## Persisted Artifacts

Use a dedicated research directory and do not share paths with configured M0
model or validation artifacts:

- `lead5m_future_oos_events_v1.csv`: append-only admitted event facts;
- `lead5m_future_oos_state_v1.json`: durable consumed identities, frozen
  identity, coverage, and current readiness;
- `lead5m_future_oos_report_v1.json`: replaceable derived report;
- a lock adjacent to the state for single-writer updates.

The CSV records event/window/quote/target timestamps, outcome, active quote,
raw structural probability, frozen constant baseline, quote health, session,
volatility bucket, source lineage, and protocol hashes. It contains no fitted
prediction and no execution decision.

State publication is atomic. Event persistence occurs before the state marks
that event consumed. Restart reconciliation deduplicates an event already in
the CSV, so a crash cannot create two scored observations.

## Metrics And Hard Gates

The report always shows point estimates and uncertainty while accumulating.
It cannot report `validated` until all predeclared gates pass:

- at least 240 independent future events;
- at least 48 hours from first to last eligible target;
- at least 50 events in each Asia, Europe, and US UTC-session bucket;
- at least 50 events in every frozen low, mid, and high volatility bucket;
- active-quote AUC at least `0.55`;
- one-hour block-bootstrap AUC 95% lower bound greater than `0.50`;
- active-quote Brier and Log Loss both beat the fixed `0.5`, frozen training
  rate, and paired raw-structural benchmarks;
- the paired block-bootstrap improvement interval is strictly positive for
  both Brier and Log Loss;
- ECE, calibration slope/intercept, high-confidence count and calibration gap
  pass the existing M0 probability-quality limits;
- no sufficiently populated session or volatility slice has unacceptable
  Brier degradation;
- no identity, chronology, duplicate-conflict, or data-quality blocker exists.

The exact numeric calibration and slice thresholds reuse the existing M0
validation defaults unless this design explicitly declares otherwise. Multiple
looks do not change the frozen gates. Passing early does not reduce minimum
sample or coverage requirements.

## State Labels And CLI Wording

The CLI uses only these meanings:

- `等待未来样本`: no eligible post-freeze event;
- `Lead5m信号验证中`: accumulating, with event/span/session/volatility progress
  and every blocker shown;
- `Lead5m排序信号通过`: all signal-channel gates passed, but no calibrated model
  exists and Paper/Live remain disabled;
- `Lead5m信号失效`: a completed predeclared evaluation fails quality gates.

It must not display `模型已验证`, a trade direction, or an execution
recommendation during this phase.

## After A Signal Passes

A passing signal does not immediately become a model. A later, separately
designed calibration phase may fit a simple calibration model on a newly frozen
cohort. That fitted artifact must then be evaluated on another strictly later
future cohort. The current historical holdout and the signal-validation cohort
cannot be relabeled as untouched model OOS.

## Failure Handling

- Missing source files produce a visible unavailable status and no state
  mutation.
- Truncated active CSV tails are ignored only when the existing loader can
  prove the preceding records complete; malformed complete records fail.
- Protocol or frozen-identity mismatch fails before reading outcomes into the
  evaluator.
- Atomic-write or lock failure leaves the prior durable state readable.
- Rejected observations remain auditable without entering metric denominators.
- The updater never creates or replaces M0, Crowd Entry, Paper, or Live model
  artifacts.

## Verification

Focused tests must cover:

- strictly-post-freeze admission and no historical backfill;
- exact window, target, quote-as-of, settlement, and protocol checks;
- late, flat, stale, wide, unresolved, and mismatched rejection reasons;
- duplicate idempotency and conflicting-duplicate failure;
- crash between event append and state publication followed by recovery;
- archive plus active-source loading without double counting;
- deterministic metrics and one-hour block bootstrap;
- AUC, probability, coverage, slice, and high-confidence blockers;
- frozen identity mismatch and new-version isolation;
- CLI waiting, accumulating, passed-signal, and failed-signal wording;
- explicit proof that Paper/Live and existing model paths are untouched.

Run focused suites first, then formatting, all targets, and a release build.
A supervised dry run must use temporary output paths before the first real
state is initialized.

## Rollout

1. Implement and verify the updater, state, report, CLI, and optional watcher.
2. Run a temporary replay that proves every historical row is rejected by the
   new freeze boundary.
3. Initialize the real state once, recording its immutable identity and wall
   clock.
4. Start the updater beside the existing research services without a new
   collector.
5. Observe until all sample and coverage gates complete; do not fit during the
   accumulation period.
