# Ten-Minute Pricing + Path Risk Joint Shadow Design

## Goal

Build an isolated research-only layer that joins the frozen M2/M3 terminal probabilities with Path Risk V2 excursion forecasts on the exact same ten-minute event. The first version preserves every upstream prediction, emits no adjusted probability, starts no producer, and never trades.

## Why a deterministic shadow comes first

M2/M3 estimate terminal `UP/DOWN` at different phases. Path Risk is direction-neutral and estimates upper/lower excursion quantiles. Its current contract does not contain touch, recovery, or terminal-direction probabilities. Averaging these outputs or inventing a Monte Carlo correlation would manufacture information that the upstream artifacts do not provide.

The first version therefore classifies observable relationships and measures their settled outcomes. A fitted stacker is a later candidate only after paired Future OOS proves incremental probability value.

## Ownership and dependencies

The implementation belongs to `trading-research`.

- It reads canonical M2/M3 Future OOS state and Path Risk raw-only V2 state.
- It does not import `trading-runtime` and does not call upstream inference code.
- It never writes into either upstream output directory.
- It owns a separate output directory, identity, state, ledger, report, and writer lock.
- Its launcher only starts the joint shadow reader. It never starts M2/M3, Liquidity, Path Risk, Polymarket, or the trading runtime.

## Exact event join

The join key is `(window_start_ms, target_settlement_ms)` with an explicit phase. Raw producer event IDs are retained for provenance but are not assumed to share a prefix.

An input is admitted only when:

- the M2 or M3 phase is exactly declared;
- `target_settlement_ms == window_start_ms + 600_000`;
- the M2/M3 and Path Risk target settlement are identical;
- observation times are causal and belong to the declared phase;
- identities and model hashes remain unchanged for the lifetime of the joint output;
- duplicate records are byte-equivalent or rejected;
- a settled M2/M3 outcome and Path Risk settlement agree on the event time.

Nearest-time matching and retrospective backfill after a prediction deadline are forbidden.

## Multi-axis state model

The system preserves orthogonal axes instead of compressing all information into a score.

### Input status and reasons

Primary status:

- `Complete`
- `Partial`
- `Awaiting`
- `Unavailable`
- `Invalid`

Structured reasons may coexist:

- awaiting or missing M2;
- awaiting or missing M3;
- awaiting or missing Path-M2;
- awaiting or missing Path-M3;
- stale input;
- duplicate conflict;
- identity mismatch;
- phase mismatch;
- settlement mismatch;
- outcome conflict;
- malformed probability or non-monotone path quantiles.

Missing inputs are never converted to zero, 0.5, or a symmetric path.

### Pricing relation

Each probability is retained exactly. The frozen policy contains an uncertainty band and a material logit-change threshold. Classification is one of:

- `AlignedUp`
- `AlignedDown`
- `StrengtheningUp`
- `StrengtheningDown`
- `WeakeningUp`
- `WeakeningDown`
- `FlipUpToDown`
- `FlipDownToUp`
- `BothUncertain`
- `M2Only`
- `M3Only`
- `Unavailable`

Strengthening and weakening use logit movement, not raw percentage-point movement.

### Path geometry

For both M2 and M3, retain raw upper/lower P50, P80, and P95 plus volatility regime. Validate finite, non-negative, non-crossing quantiles. Geometry is classified as:

- `Symmetric`
- `UpperDominant`
- `LowerDominant`
- `WideTwoSided`
- `Contracting`
- `Expanding`
- `DominanceFlip`
- `PhaseOnly`
- `Unavailable`
- `Invalid`

Dominance thresholds and width thresholds are frozen in the joint policy and included in the identity hash.

### Strike survival

At each phase, compare the observed signed distance to the fixed strike with the adverse-side raw Path Risk quantiles. For an UP direction, adverse excursion is lower-side risk; for DOWN, it is upper-side risk.

- `ProtectedP95`: margin exceeds adverse P95.
- `ProtectedP80`: margin exceeds P80 but not P95.
- `FragileP50ToP80`: margin exceeds P50 but not P80.
- `ExposedInsideP50`: margin is positive but no larger than P50.
- `AlreadyWrongSide`: the price is already on the opposite side of the strike.
- `DirectionUncertain`
- `PathUnavailable`
- `Invalid`

This is a quantile-relative exposure classification. It is not a probability of touching or recovering.

### Joint interpretation

The final interpretation is deterministic and includes:

- `DirectionalAndProtected`
- `DirectionalButFragile`
- `DirectionalButExposed`
- `PricingConflictPathSupportsM2`
- `PricingConflictPathSupportsM3`
- `PricingConflictPathNeutral`
- `UncertainUpperAsymmetry`
- `UncertainLowerAsymmetry`
- `ExtremeTwoSidedRisk`
- `InsufficientEvidence`
- `InvalidJoin`

The record also retains every axis, so downstream analysis never has to reverse-engineer the interpretation label.

## Lifecycle and persistence

One joint event progresses monotonically:

1. M2 opportunity appears.
2. M2 probability and Path-M2 may produce an M2 shadow interpretation.
3. M3 probability and Path-M3 may complete the final shadow interpretation.
4. The event waits for the existing upstream settlement.
5. Settlement attaches once and produces comparison metrics.

Files in the independent output directory:

- `joint_shadow_identity_v1.json`
- `joint_shadow_state_v1.json`
- `joint_shadow_events_v1.csv`
- `joint_shadow_report_v1.json`
- `joint_shadow_operations_v1.csv`
- `joint_shadow_state_v1.lock`

JSON state is atomically replaced. CSV is append-only and idempotent by record ID. Identity binds upstream identities, policy, schemas, and source paths. A changed upstream identity requires a new output directory.

## Settlement and metrics

Settlement output compares actual direction, M2 hit/miss, M3 hit/miss, joint interpretation, realized maximum up/down excursion, and P50/P80/P95 coverage.

The report includes:

- raw M2 and M3 Brier, Log Loss, AUC, ECE, calibration intercept/slope, and high-confidence errors;
- counts and directional accuracy by joint interpretation;
- error rates for `Protected`, `Fragile`, `Exposed`, flips, and uncertain cases;
- raw Path Risk coverage and pinball loss by phase, side, quantile, session, and volatility regime;
- M2-to-M3 transition tables;
- missing, awaiting, invalid, stale, and rejected counts;
- paired complete-window count and coverage across sessions/regimes.

No Brier or Log Loss is assigned to the joint interpretation because V1 emits no new probability.

## CLI display

The compact standalone CLI emits state changes rather than repeated full dumps:

```text
[联合 M2] 18:20→18:30 | M2=UP 58.2% | Path=下行P80 11.2bps | 结算线余量=16.4bps | ProtectedP80
[联合 M3] M3=UP 64.7% | 定价=StrengtheningUp | 路径=Contracting | DirectionalAndProtected
[结算对比] 实际=UP | M2=HIT | M3=HIT | 联合=DirectionalAndProtected | 下行实际=9.7bps/P80=11.2bps COVERED
```

Awaiting, missing, and invalid inputs are printed with the exact structured reason. The CLI displays `RESEARCH ONLY · NO TRADE` and never emits an execution recommendation.

## Release gates

V1 is permanently non-actionable. A later fitted joint probability candidate requires a separate protocol and explicit approval. At minimum it needs:

- 1,000 complete paired windows;
- Asia, Europe, and US coverage;
- at least 100 complete windows in low, medium, and high volatility regimes;
- event-blocked, embargoed Future OOS;
- improvement over M3 alone in both Brier and Log Loss;
- no material increase in high-confidence error;
- representative state support rather than gains from one rare bucket.

## Tests

Tests cover every state axis, all partial-input combinations, exact joins, identity drift, duplicate conflicts, phase and settlement mismatches, invalid probabilities and quantiles, UP/DOWN survival symmetry, flips, strengthening/weakening, path contraction/expansion/dominance flips, settlement idempotency, outcome conflicts, persistence recovery, report denominators, CLI lifecycle rendering, launcher isolation, and architecture boundaries.
