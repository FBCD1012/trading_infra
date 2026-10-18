# Market Evidence State Stabilization Design

## Objective

Stop repeated repairs to the live "state layer" by separating four concepts that are currently allowed to leak into one another:

1. feed and evidence health;
2. observable market facts;
3. model routing and probability output;
4. prediction and settlement lifecycle.

The first release is additive and research-only. It does not change any fitted model, probability, threshold, sample admission rule, execution behavior, or existing artifact.

## Diagnosis

The current system already records useful facts, but they have different owners and clocks:

- rolling-entry research owns multi-scale aggressive-flow, displacement, path-efficiency, and candle context;
- continuous-depth research owns a three-phase common-radius projection and imbalance;
- same-wall process collection owns sampled execution, cancellation, refill, lifetime, and pressure-aligned response;
- runtime health owns source age, sequence continuity, warm-up, quality epochs, and recovery barriers;
- individual CLIs reduce those sources to route labels such as `CONTINUOUS_STATE_GATE` or `ABSORPTION_CANDIDATE`.

Consequently, a source restart can appear to be a market-state transition, a model route can be presented as market evidence, and a wall snapshot can be described as absorption without a complete wall lifecycle. State semantics also move when a prediction target changes from fixed-window settlement to entry-plus-ten-minutes.

## Considered Approaches

### A. Display-only repair

Add more fields to the current CLI. This is fast, but every CLI would continue reconstructing meaning from incompatible reports. It does not stabilize persisted evidence or replay/live parity.

### B. Canonical evidence snapshot, then descriptive state

Add an immutable, target-neutral evidence contract, project existing sources into it, and derive a separately versioned descriptive state. Model and CLI outputs reference the snapshot identity instead of recomputing evidence. This is the selected approach.

### C. Replace the fitted state/model stack now

Retrain a new model that combines every available feature. This would mix protocol repair with statistical selection, invalidate current OOS comparability, and make it impossible to tell whether an improvement came from evidence correctness or model fitting.

## Ownership And Contracts

### Core: pure immutable contracts

`trading-core` owns `MicrostructureEvidenceV1` and its pure validation. The contract contains no probability, order instruction, threshold-selected state, or I/O handle.

Every snapshot binds:

- symbol;
- decision/as-of time;
- target-neutral evidence identity;
- source identities and quality epochs;
- exchange event, local receive, durable, and publication clocks;
- per-source availability with stable machine-readable reasons;
- multi-scale trade facts;
- price-response facts;
- continuous-depth facts;
- optional same-wall lifecycle facts;
- candle/regime context facts.

Missing evidence is represented by typed availability, never a zero-valued feature.

### Research: causal projection and descriptive state

`trading-research` owns two projections:

1. `MicrostructureEvidenceAssemblerV1` reads already-persisted facts and creates a snapshot using only evidence available by the requested as-of time.
2. `DescriptiveMarketStateV1` maps a validated snapshot to descriptive, non-probabilistic labels.

The initial labels are:

- `DIRECTIONAL_PRESSURE_WITH_RESPONSE`;
- `PRESSURE_WITH_RESPONSE_DECAY`;
- `OPPOSING_ABSORPTION_EVIDENCE`;
- `LIQUIDITY_WITHDRAWAL`;
- `CONFLICTED_OR_DISORDERED`;
- `INSUFFICIENT_EVIDENCE`.

Each label includes supporting fact references, contradicting fact references, and an evidence completeness grade. Labels never imply a future direction or alter a probability.

### Runtime and health

Existing producers remain unchanged. Source health is input metadata only. A source discontinuity produces a new evidence availability epoch; it cannot itself create an absorption, momentum, or reversal label.

### Model output

Existing models retain their artifact identities and output exactly the same probability. A prediction may reference an evidence snapshot identity for audit, but version one cannot consume the descriptive label or change its probability.

### Display

The CLI renders persisted evidence and state; it cannot recompute either. Compact output separates:

```text
证据  买压增强｜价格响应增强｜卖盘补单慢
状态  方向压力获响应｜反证：上方近墙｜完整度 3/4
模型  原联合58.4%｜成交专家64.2%｜门控53.1%｜最终61.7%
生命周期  已预测｜等待入场后10分钟结算
```

If same-wall evidence is sampled or unavailable, the display says so and does not claim absorption or iceberg behavior.

## Data Flow

```text
Raw Tape / immutable collected facts
        |
        +-- source health and clocks --------> EvidenceAvailability
        +-- aggTrade multi-scale facts ------> TradeImpulseFacts
        +-- price path ----------------------> PriceResponseFacts
        +-- continuous depth ----------------> DepthResponseFacts
        +-- same-wall sampled process -------> Optional WallLifecycleFacts
        +-- closed candles ------------------> RegimeContextFacts
                                                |
                                                v
                                  MicrostructureEvidenceV1
                                                |
                               +----------------+----------------+
                               |                                 |
                               v                                 v
                    DescriptiveMarketStateV1           existing frozen model
                               |                                 |
                               +---------------+-----------------+
                                               v
                                         read-only CLI
```

## Causality And Identity

- Every component fact must have `available_at_ms <= as_of_ms`.
- Exchange event time alone never proves local availability.
- Snapshot identity hashes the protocol, symbol, as-of time, source identities, quality epochs, and component fact identities.
- A quality epoch change closes the previous evidence lineage. It is an availability boundary, not a market transition.
- Fixed-window and entry-plus-ten-minute predictions may reference the same target-neutral evidence snapshot, but their model and settlement identities remain distinct.
- Replays must reproduce the same snapshot bytes and descriptive state as live assembly for the same persisted inputs.

## State Semantics

The state projection uses direction-normalized facts rather than universal raw thresholds. It first establishes whether short and medium horizons agree on aggressive-flow direction, then checks whether price displacement and path efficiency are aligned, improving, decaying, or contradictory. Wall lifecycle facts may strengthen an absorption description only when execution attribution and refill evidence are present.

Version one intentionally does not estimate an institution, iceberg identity, future return, or probability adjustment. Those are separate research questions.

## Failure Handling

- Missing or stale component: preserve the snapshot with that component unavailable if the minimum trade/clock contract remains valid; otherwise reject the snapshot with a stable reason.
- Sequence or generation boundary: close the lineage and prohibit cross-boundary lifecycle inference.
- Sampled wall evidence: retain provenance and coverage; never upgrade it to complete event history.
- Persistence failure: do not expose an in-memory state to downstream consumers.
- Protocol mismatch: fail closed for the new projection while existing collectors and models continue unchanged.

## Verification And Acceptance

1. Golden fixtures cover continuation, response decay, absorption evidence, liquidity withdrawal, conflict, missing wall evidence, and quality-epoch boundaries.
2. A snapshot containing future-available evidence is rejected.
3. Health transitions cannot change market labels when component facts are otherwise identical.
4. Missing wall evidence cannot produce an absorption label.
5. Live and replay serialization is byte-identical for the same persisted facts.
6. Existing model probabilities and model artifact hashes are unchanged before and after enabling evidence snapshots.
7. Existing prediction and settlement counts remain unchanged.
8. CLI snapshot tests prove that health, evidence, model, and lifecycle lines cannot substitute for one another.

## Rollout

1. Add and test the pure core contract.
2. Add a research-only assembler from existing stored artifacts.
3. Run offline replay and publish coverage/prevalence diagnostics; do not expose labels live yet.
4. Add read-only live persistence in parallel with current outputs.
5. Add the compact CLI projection.
6. Collect representative Future OOS evidence before testing whether state should influence probability.

Any statistical enhancement becomes a new model protocol and is evaluated separately. This stabilization work cannot promote a model or authorize trading.
