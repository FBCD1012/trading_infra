# Scientific Compute Observability Foundation Design

## Goal

Build a reusable local observability foundation for scientific calculations, then validate it on the Liquidity realtime computation chain. The foundation must expose why a calculation ran, completed, rejected, failed, or was cancelled without changing numerical results, market protocols, persistence schemas, or execution behavior.

## Architectural boundary

The generic mechanism belongs to `trading-infra::observability`. It may know about process/module identity, operation timing, structured diagnostic metadata, redaction, and the JSONL writer. It must not know about order books, Wall V2, Path RAW, liquidation logic, models, or training datasets.

Pure calculations remain in their current owner:

- deterministic facts and formulas remain in `trading-core`;
- live computation orchestration remains in `trading-runtime`;
- fitting, datasets, calibration, and OOS remain in `trading-research`.

Runtime and research modules adapt their domain facts into a small generic compute contract. The adapter is an AOP-style boundary: business code calls one observer around the existing calculation instead of embedding repeated tracing logic inside the formula.

## Alternatives considered

### 1. Add tracing statements inside every calculation

This is initially fast but duplicates timing, redaction, cancellation, rejection, and correlation logic. It also contaminates pure functions and makes event contracts drift between modules. Rejected.

### 2. Procedural macros or compiler-level instrumentation

Macros can make call sites short, but they hide control flow, complicate async cancellation and typed rejection metadata, and are costly to debug. This is unnecessary for the first local version. Rejected.

### 3. Typed runtime decorator with task-scoped guards

Use an explicit `ComputeObserver` and a per-operation `ComputeGuard`. The observer owns stable module identity; the guard owns timing and emits a terminal event exactly once. Thin domain adapters supply facts and outcome identities. This is transparent, testable, works for synchronous and asynchronous boundaries, and matches the feed lifecycle decorator already introduced. Selected.

## Core contract

`trading_infra::observability::compute` will provide:

- `ComputeObserver`: long-lived observer for one calculator/analyzer/research task;
- `ComputeOperation`: immutable operation metadata such as phase, symbol, window/event identity, and protocol/build identity;
- `ComputeInput`: source name, freshness/age, completeness, quality state, and optional source sequence identity;
- `ComputeOutput`: output identity and quality only, never the full business payload;
- `ComputeGuard`: starts the timer and guarantees one terminal outcome;
- `ComputeOutcome`: completed, rejected, failed, or cancelled.

The intended shape is explicit:

```rust
let operation = observer.begin(
    ComputeOperation::new("liquidity.snapshot")
        .with_symbol("BTCUSDT")
        .with_input(ComputeInput::fresh("depth", depth_age_ms))
        .with_input(ComputeInput::fresh("agg_trade", trade_age_ms)),
);

let snapshot = build_engine_snapshot_with_policy(...);

operation.complete(
    ComputeOutput::new("liquidity_api_snapshot.v1")
        .with_event_id(source_event_id)
        .with_quality("execution_grade", snapshot.is_execution_grade),
);
```

Rejected calculations explicitly call `reject(reason_code, message)`. Errors call `fail(error)`. Dropping an unfinished guard emits `compute.cancelled`, covering task cancellation and early unwinding without requiring domain cleanup code.

The aspect must not catch panics or alter return values. It observes existing control flow only.

## Event protocol

Events remain `observability_event.v1` and reuse the existing process, module, session, run, symbol, window, event, dataset, model, protocol, and build fields.

Stable event codes:

- `compute.started` at DEBUG;
- `compute.completed` at DEBUG;
- `compute.rejected` at WARN;
- `compute.failed` at ERROR;
- `compute.cancelled` at WARN.

Every terminal event contains:

- `operation_id` shared with `compute.started`;
- `phase`;
- `latency_ms`;
- compact input health summaries;
- terminal status;
- rejection reason or redacted error chain when applicable;
- output identity when completed.

High-frequency started/completed pairs use the existing per-module/event sampling policy. WARN and ERROR outcomes are never intentionally sampled away. The operation correlation ID makes a retained event independently useful even if its paired DEBUG event was sampled.

Inputs expose ages and health, not raw prices, depth levels, trades, trajectories, feature vectors, probabilities, or labels. Observability logs never become training inputs or model facts.

## Liquidity first vertical slice

The first adapter covers two live computations:

1. `liquidity.snapshot`
   - inputs: depth, aggTrade, bookTicker, OI, candles, and Wall V2 source health;
   - output: snapshot event identity, protocol, execution-grade flag, generated timestamp;
   - completion latency: time spent constructing the snapshot, separate from upstream data age.

2. `liquidity.wall_v2.snapshot`
   - inputs: depth sequence continuity, depth freshness, aggTrade health, engine warmup state;
   - outcomes: completed with topology identity and readiness quality; rejection is emitted only if existing orchestration explicitly skips the calculation with a domain reason;
   - output: protocol and compact readiness/quality facts.

`warmed_up=false` or `execution_grade=false` remains a completed calculation with degraded output quality. The observer must not reinterpret a valid unavailable snapshot as a rejected calculation.

The existing `build_engine_snapshot_with_policy` and Wall V2 engine methods stay pure and unchanged. Observation is applied in `liquidity_driver`, where the live orchestration and clocks already exist. HTTP delivery remains a transport event rather than being mislabeled as scientific calculation.

## Lifecycle and health

Each long-lived compute observer declares a `ModuleDescriptor` with `ObservabilityLayer::Compute` and `ModuleKind::Calculator`. It emits registered, started, healthy, degraded/unavailable where supported by real outcomes, recovered, and stopped through the existing module lifecycle contract.

Version one will not invent health thresholds from latency. A calculation becomes degraded or unavailable only from explicit domain rejection/failure policy supplied by its adapter. Latency is measured evidence, not an automatic health conclusion.

## Error and cancellation behavior

- A rejection is a valid fail-closed domain result and does not become an exception.
- A failure records the full redacted error chain.
- A dropped unfinished operation records cancellation once.
- Observability queue pressure never blocks the calculation path; existing DEBUG/TRACE drop accounting applies.
- Failure to emit observability does not alter the calculation result or persistence outcome.
- No span or guard may hold locks from the order book, Wall V2 engine, persistence layer, or model runtime.

## Testing strategy

1. Protocol tests prove required fields, stable codes, correlation identity, redaction, and legacy compatibility.
2. Guard tests prove exactly one terminal event for complete, reject, fail, and drop/cancel.
3. Timing tests use an injected monotonic clock rather than sleeps.
4. Liquidity adapter tests verify input age/quality projection without copying business payloads.
5. Integration tests drive a complete and a rejected snapshot and reconstruct the chain from JSONL.
6. Architecture tests ensure pure calculation modules do not import observability and new compute modules use the common aspect instead of direct event strings.
7. Workspace format, all-target compilation, and tests verify that data, model, and API protocols remain unchanged.

## Rollout

This batch delivers the generic foundation plus Liquidity snapshot and Wall V2 adapters. The next adapters can reuse the same contract in this order:

1. Path RAW observation, trajectory, settlement, and persistence;
2. liquidation feature extraction and cascade analysis;
3. realtime model inference and quality gates;
4. offline dataset building, fitting, validation, and artifact publication.

No remote telemetry, Grafana, active alerts, model promotion, or trading behavior is added.
