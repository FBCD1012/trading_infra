# Crowd Entry v5/v6 Dual-Shadow Sampling Design

## Goal

Collect independent, live Shadow samples that can measure both probability quality and signal
readiness timing without changing Paper or Live execution. Use those samples to select and validate
calibration strictly out of sample before any v6 artifact can be promoted.

## Non-negotiable constraints

- Probability quality is the primary objective. Directional hit rate cannot substitute for Brier,
  log-loss, reliability, or calibration evidence.
- Paper and Live execution remain disabled and unchanged.
- v5 and v6 retain their own first-ready clocks so an earlier model is not delayed by the other.
- The fair comparison uses identical signal timestamps, target timestamps, entry-price protocol, and
  settlement-price protocol.
- A missing or stale input produces `NotReady`; it never produces an invented 50% probability.
- Frozen probability, seed, artifact/model identity, and `T0 + 600 seconds` target are immutable.
- No manual probability cap is introduced. Unsupported probability regions fail closed.

## Why new samples are required

The current report contains 1,804 calibrated OOS rows, but they cover only about 2 hours 37 minutes.
Those rows are emitted every five seconds while predicting overlapping ten-minute targets, so they
are highly correlated and do not represent 1,804 independent decisions. Only folds 2 and 3 contain
calibrated OOS predictions, and every scored row belongs to the US/low-volatility slice. The existing
v5 settlement file contains only 92 timely directional rows and has no complete exact-timestamp
matches with the v6 OOS rows.

Dense five-second frames remain useful for the historical joint-path reservoir. Formal probability
validation must instead count independent first-ready decision events.

## Chosen architecture: neutral opportunity clock and two ledgers

A research-only opportunity state engine owns the comparison clock. An opportunity begins when the
shared Crowd Entry inputs form a research candidate; it does not begin from a v5 or v6 freeze. One
opportunity remains one independent decision event even though its market state is evaluated every
five seconds.

Every five-second evaluation records the shared market frame and independently evaluates v5 and v6.
The system maintains two kinds of immutable freezes:

1. **Model-specific first-ready freeze**
   - v5 and v6 each freeze at their own first Ready evaluation.
   - These freezes measure readiness delay and the probability quality available at the model's
     earliest usable time.
   - Each freeze settles at its own `signal_ts_ms + 600_000` target.

2. **Common-timestamp comparison freeze**
   - Created at the first five-second frame where both models are simultaneously Ready.
   - Both probabilities are evaluated from that exact frame. An earlier frozen value is not reused.
   - Both rows share the same signal timestamp, target timestamp, entry-price protocol, and
     settlement-price protocol.
   - This is the only ledger used for paired v5/v6 Brier and log-loss comparison.

Using a neutral clock avoids biasing the experiment toward either v5 or v6. Keeping both ledgers
separates the question "which model becomes usable earlier?" from "which model is more accurate at
the same time?"

## Recorded data

The dual-shadow output is versioned and isolated from existing v5 records. It records:

- opportunity and candidate identity;
- model version, artifact identity, acceptance/research state, and deterministic seed;
- evaluation, first-ready, signal, target, actual, and lag timestamps;
- Ready/NotReady state and explicit blockers;
- raw and calibrated UP/DOWN probabilities when available;
- requested and valid path counts, effective-neighbor count, and evaluation latency;
- entry and settlement prices plus their protocols;
- session, volatility, data-quality, and missing-feed state;
- trade flow, CVD, depth pressure, order-book age, detected additions, estimated cancellations,
  suspected spoof liquidity, and rapid-execution state;
- settlement direction, prediction correctness, Brier score, and timeliness.

The runtime also persists active opportunities, immutable freezes, and pending settlements in a
versioned atomic state file. Append-only CSV outputs are idempotent by stable record ID and rotate
incompatible schemas rather than mixing versions.

## State and failure handling

- Only one freeze of each kind is allowed per opportunity/model identity.
- One model may freeze even when the other remains NotReady; no paired comparison is emitted until
  both are Ready on the same frame.
- Stale feeds, broken depth chains, missing trades, or simulation timeouts invalidate only the
  current evaluation and do not mutate an existing freeze.
- Duplicate market events, restart replay, and repeated settlement delivery cannot duplicate rows.
- Restart restores active opportunities, model-specific freezes, comparison freezes, and pending
  exact-target settlements before processing new events.
- A structurally valid but rejected v6 candidate may run only in Shadow and every row is marked
  research-only/rejected.
- The sampler refuses to start if Paper or Live execution is enabled.

## Independent sample and settlement rules

- Five-second frames are dense research inputs, not independent validation samples.
- One opportunity contributes at most one first-ready sample per model and one common-timestamp pair.
- A settlement is scoreable only when the first valid aggregate trade at or after the exact target
  boundary is within the permitted lag.
- Flat, late, missing, or protocol-incompatible outcomes remain auditable but are excluded from
  probability metrics.
- Re-arming creates a new opportunity only after the previous opportunity reaches its terminal
  handoff/expiry state; five-second updates never create extra independent events.

## Calibration and model selection

Model selection uses nested chronological validation:

- Outer purged walk-forward folds are reserved for final OOS scoring.
- Inner prior-only folds compare identity calibration, regularized Platt calibration, and Beta
  calibration.
- A calibrator is selected only from data strictly before the outer validation fold.
- If no fitted calibrator improves both Brier and log loss in the inner validation, identity
  calibration is retained.
- Outer-fold labels never tune the calibrator, neighbor configuration, feature weights, or model
  choice.
- Unsupported calibration regions return NotReady rather than applying an arbitrary probability
  ceiling.

Neighbor configuration and feature-weight research begins only after the sampling gate below is
met. It uses the same nested prior-only selection and cannot reuse final OOS labels.

## Fixed promotion gates

Promotion requires all of the following:

- at least 500 timely, independently settled first-ready events;
- at least 14 calendar days of data;
- at least four chronological folds that each contain calibrated OOS scores;
- at least 75 independent scored events in every effective fold;
- at least 100 independent events in each of Asia, Europe, and US sessions;
- at least 50 independent events in each low-, medium-, and high-volatility bucket;
- at least 300 timely exact-timestamp v5/v6 comparison pairs;
- calibrated v6 Brier below raw v6, paired v5, and the fixed 0.25 baseline;
- calibrated v6 log loss below raw v6 and paired v5;
- expected calibration error no greater than 0.03;
- at least 30 predictions at or above 75% directional confidence, with observed accuracy
  statistically consistent with that confidence;
- no materially degraded outer fold;
- no session, volatility, direction, or data-quality slice with probability reversal;
- complete provenance, source hashes, artifact hash, and reproducible fixed-seed command.

Configured fold count and effective scored fold count are separate report fields. Only effective
scored folds satisfy the fold gate.

## Rollout

1. Run a 72-hour Shadow pilot to validate schemas, missingness, idempotency, restart recovery,
   settlement timeliness, and v5/v6 timestamp pairing.
2. If the pilot is healthy, collect continuously for at least 14 days.
3. Produce daily health summaries only; do not fit or promote during collection.
4. After the fixed data gates are met, run the nested walk-forward calibration/model-selection job.
5. Publish only an accepted artifact; otherwise retain the candidate and every blocker.

## Verification strategy

- Contract tests prove stable identities, exact clocks, immutable freezes, and schema round trips.
- State-engine tests cover opportunity creation, independent Ready times, common Ready, expiry,
  settlement handoff, and re-arming.
- Recorder tests cover atomic state, append idempotency, schema rotation, and restart recovery.
- Settlement tests prove identical comparison timestamps and exact `T0 + 600 seconds` resolution.
- Research tests prove independent-event counting, effective-fold counting, coverage gates, paired
  v5/v6 metrics, reliability/ECE, high-confidence errors, and fail-closed promotion.
- Process tests prove the sampler rejects Paper/Live and that Shadow never releases a formal signal.
- Full regression tests must confirm existing v5 persistence and Paper/Live behavior are unchanged.
