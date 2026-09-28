# Liquidity Attribution Concurrency and OI Cooldown Design

## Goal

Remove the depth-attribution head-of-line stall without changing market-data order, Wall lifecycle semantics, persistence schemas, or release gates. Stop Open Interest refresh from repeatedly producing local HTTP 503 failures while the shared Binance REST gateway is already enforcing an HTTP 418 IP cooldown.

This change does not weaken freshness or causality checks, bypass the shared REST gateway, clear persisted cooldown state, or promote any research output to trading.

## Confirmed Failure Modes

The historical 418ms liquidity task was a trade-dispatch task whose `delta.tick` synchronously drained several pending depth-attribution intervals. Most wall time was spent off-CPU inside repeated `delta.row_build` phases. Because computation and state mutation shared one ordered worker, one descheduled computation blocked all later work.

Open Interest did not fail because the local 1,200-weight budget was exhausted. Binance returned HTTP 418 for `/fapi/v1/openInterest`; the shared gateway persisted an IP cooldown and correctly returned local HTTP 503 to later callers. The runtime treated each local cooldown rejection as a new ordinary upstream failure.

## Architecture

### Parallel attribution computation

Depth-delta attribution becomes a two-stage pipeline:

1. A bounded compute pool performs only the pure row-building calculation. The default pool size is two workers. Every job carries the source sequence, generation, event identity, depth input, and the immutable trade evidence required by that interval.
2. The existing ordered analysis owner receives completed results through a bounded completion channel. Results may complete out of order, but a reorder buffer commits them strictly by source sequence.

Behavior-window mutation, recorder enqueue, publication, maintenance accounting, and generation admission remain on the ordered owner. The pool never publishes or mutates live state.

`delta.tick` no longer drains and computes every covered interval synchronously. It submits work up to a bounded in-flight limit, drains ready completions, and returns. Completion notification schedules another lightweight ordered tick so results do not depend on a later market event.

Reset and reconnect increment the generation. Completions from an older generation are discarded before commit and are observable as stale results, never as valid facts.

### Backpressure and failure behavior

Submission and completion queues are bounded. Queue saturation fails closed through the existing generation invalidation path; no producer waits on computation. The reorder buffer has the same finite bound as in-flight work. Missing sequence results, worker panic, or channel closure invalidate derived output instead of skipping an interval.

Trace records submission age, compute wall and thread CPU time, completion age, reorder wait, in-flight count, and stale-generation drops. Existing event identifiers remain attached end to end.

### Open Interest cooldown awareness

The local REST client gains a typed gateway-status read. Before an OI refresh, the runtime checks the gateway status:

- If `cooldown_until_ms` is in the future, no `/openInterest` request is sent.
- The OI state records `IP_COOLDOWN`, the cooldown deadline, and a zero-attempt outcome without increasing ordinary consecutive upstream failures on every timer tick.
- The scheduler waits until the cooldown deadline, with a small deterministic safety margin, before allowing one recovery probe.
- A successful probe resumes the normal interval. Another HTTP 418 relies on the gateway to persist the new deadline.

The last valid OI value remains available for audit, but existing freshness rules still determine whether it is usable. The gateway remains the only component that owns Binance request weights and cooldown persistence.

A dedicated Binance REST proxy or fixed egress IP can be configured outside this change. Code cannot remove an upstream ban on a shared proxy IP.

## Compatibility

- Market-data ingestion remains non-blocking.
- Depth and trade source order is preserved at commit.
- Wall and behavior protocols, JSON/CSV schemas, CLI arguments, health endpoints, and settlement behavior remain unchanged.
- New OI cooldown metadata is additive; older readers continue to consume the existing availability, value, error kind, and freshness fields.
- No existing research data is rewritten.

## Verification

Tests are written before production changes:

1. Two attribution jobs complete in reverse order but commit in source order.
2. A generation reset discards an old completion and publishes no stale result.
3. A saturated compute or completion queue invalidates derived output without blocking the producer.
4. An injected 400ms compute wait does not block unrelated ordered control work and is attributed to the compute stage.
5. An active gateway HTTP 418 cooldown produces zero upstream OI requests and schedules the next probe at the cooldown deadline.
6. Cooldown expiry allows exactly one probe; success restores normal refresh behavior.

Focused crate tests run first, followed by formatting, affected architecture tests, workspace checks, and workspace tests. No live collector is started as part of implementation verification.
