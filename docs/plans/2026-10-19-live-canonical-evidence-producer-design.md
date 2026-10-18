# Live Canonical Evidence Producer Design

## Objective

Feed the existing canonical microstructure evidence/state/display stack with causal live facts that are currently missing from the operator pipeline:

- exact 5/15/30/60/120/180-second aggressive-trade horizons;
- the market regime derived from the 20 one-minute candles closed before the decision;
- already-sealed continuous-depth and sampled same-wall lifecycle evidence.

The change is additive and research-only. It does not alter the frozen joint model, fitted probabilities, confidence threshold, settlement target, sample admission, existing artifacts, or trading behavior.

## Selected Startup Boundary

The live producer does not replay or REST-backfill the 20 minutes before process startup. It starts collecting from the first live frame and reports `INSUFFICIENT_20M_HISTORY` until it has accumulated 20 minutes of continuous, gap-free local evidence.

During warm-up:

- the frozen joint model may continue producing its existing result;
- the new enhancement evidence cannot intervene;
- the CLI explicitly reports the missing 20-minute history;
- elapsed wall-clock time alone cannot complete warm-up if a source boundary or gap occurred.

This keeps startup behavior causal and prevents historical replay from being confused with evidence available to the live decision.

## Considered Approaches

### A. Additive producer in the existing research collector

Maintain an independent causal trade-history buffer in the existing collection process, derive canonical facts at the decision phase, and atomically publish an immutable evidence snapshot to the existing sidecar inbox. This is selected because it reuses the established source, depth, wall, identity, and lifecycle plumbing without changing the old prediction protocol.

### B. Extend the old prediction record

Add optional trade and candle fields to `Prediction` and `PhaseSnapshot`. This reduces the number of files but couples target-neutral evidence to a model-specific protocol and risks identity/replay compatibility. It is rejected.

### C. Add an independent Raw Tape reconstruction daemon

Reconstruct all evidence independently from Raw Tape. This gives strong isolation but duplicates order-book and stream reconstruction, increases operational complexity, and can introduce a second interpretation of source continuity. It is deferred, not required for the first live producer.

## Ownership And Contracts

### Pure feature builder

`trading-research` owns one pure feature builder shared by historical rolling-entry research and the live producer. It computes the same names, ordering, units, and definitions for:

- trade count log;
- quote-volume log;
- signed-notional ratio;
- displacement in basis points;
- path range and path length in basis points;
- response efficiency;
- closed-candle and 5/10/20-minute regime facts.

Historical and live code cannot maintain separate formulas.

### Live history buffer

The live collector owns a bounded chronological buffer containing at least 20 minutes plus the longest trade horizon. Every observation preserves exchange event time, local receive time, and source lineage. The buffer is reset across an unbridgeable source generation or sequence boundary.

The producer never converts missing history to zero-valued features.

### Canonical evidence publication

At the configured decision phase, the producer:

1. freezes the as-of time;
2. selects only facts locally available by that time;
3. computes exact trade and closed-candle features;
4. attaches already-sealed depth and sampled same-wall lifecycle evidence when compatible;
5. assembles and validates `MicrostructureEvidenceV1`;
6. atomically publishes one immutable JSON snapshot to the evidence sidecar inbox.

The existing sidecar remains the only component allowed to persist the corresponding descriptive market state.

## Data Flow

```text
live aggTrade + source clocks
            |
            v
gap-aware 20m causal history
            |
            +--> exact 5/15/30/60/120/180s trade facts
            +--> 20 closed 1m candles and regime facts
            |
sealed continuous depth + sampled same-wall facts
            |
            v
MicrostructureEvidenceV1 (atomic inbox publication)
            |
            v
existing evidence sidecar -> descriptive state -> read-only four-line CLI

frozen joint/model output ------------------------------^ audit-only join
prediction/settlement lifecycle ------------------------^ audit-only join
```

## Causality And Continuity

- Every input must satisfy `available_at_ms <= as_of_ms`.
- Exchange event time cannot substitute for local availability time.
- All candles used by the regime component must be closed before the as-of time.
- A missing minute, source generation change, or unbridgeable trade gap invalidates the 20-minute regime component and restarts its continuous warm-up.
- Shorter trade horizons may remain available when the regime component is unavailable, but absence is typed and the enhancement cannot silently treat it as neutral.
- Depth and wall evidence must match symbol, phase, compatible source lineage, and causal availability.
- Restarted processes create new live provenance; they do not inherit in-memory warm-up state.

## Operator Display

After sidecar parity is proven, the operator CLI reads persisted outputs and renders four concise lines:

```text
结论  开多/开空 概率｜目标时间｜RESEARCH ONLY
依据  原联合｜增强移动｜动态权重｜核心成交/盘口事实或缺失原因
结果  最近预测与实际｜累计命中/结算状态
样本  OOS有效数｜待结算｜证据覆盖｜当前预热/连续性状态
```

The CLI performs no probability arithmetic, thresholding, evidence classification, or fallback selection. It only renders persisted model, evidence, state, and lifecycle records.

## Failure Handling

- Less than 20 minutes of continuous history: publish typed regime unavailability `INSUFFICIENT_20M_HISTORY`; do not backfill.
- Source boundary or gap: close the old lineage, invalidate affected components, and restart causal warm-up.
- Missing depth or wall evidence: preserve typed unavailability and allow the frozen baseline to remain auditable; do not substitute zero facts.
- Feature mismatch or non-finite value: reject the new snapshot and retain the previous immutable artifacts without rewriting them.
- Persistence failure: do not expose an in-memory snapshot to the sidecar or CLI.
- Protocol or identity mismatch: fail closed for the new evidence path while leaving the existing frozen model and collector outputs unchanged.

## Verification And Acceptance

1. Historical and live fixtures produce byte-identical feature names, ordering, and values for the same causal trade tape.
2. No canonical regime evidence is available before 20 minutes of continuous live history.
3. A continuity break at minute 19 restarts warm-up; elapsed process time cannot bypass it.
4. Future trades and the still-open minute candle cannot enter a snapshot.
5. Exact 60/120/180-second facts are present and independently checked against hand-computed fixtures.
6. Typed depth/wall absence cannot become zero-valued pressure.
7. Atomic publication and restart tests cannot expose partial JSON or reuse stale identity.
8. Existing prediction probabilities, settlement counts, and model hashes remain unchanged when the producer is disabled or warming up.
9. The four-line CLI is a read-only rendering of persisted artifacts and explicitly displays the 20-minute warm-up reason.
10. Live collection is not restarted or promoted until focused tests, workspace checks, replay/live parity, and an offline sidecar smoke test pass.

## Rollout

1. Extract and test the shared pure feature builder.
2. Add and test the gap-aware live history and 20-minute warm-up contract.
3. Add canonical evidence assembly and atomic inbox publication to the research collector.
4. Run historical/live parity fixtures and offline sidecar smoke tests.
5. Attach persisted evidence/state to the compact CLI without changing prediction behavior.
6. Collect research-only Future OOS evidence before considering any new dynamic weighting or live promotion.

