# Alpha Window Event Lifecycle Design

## Goal

Model Alpha as a one-time event inside an aligned ten-minute market window.
The first match of a rule creates a durable trigger. Later snapshots record the
market path until the fixed window boundary; they never re-trigger the same
rule in that window.

This design applies first to realtime microstructure Paper rules such as
`MSR-REV-LONG` and `S2C-SHORT-OI-DEPTH-CVD`. It preserves Live, Paper, and
Research stage isolation.

## Root Problem

The current model overloads `matched` with two meanings:

1. the rule predicate is true on the current 500 ms snapshot;
2. an Alpha opportunity exists as an event.

For microstructure rules, the first fact can change on every snapshot. Depth,
flow state, value-area position, and feed latency therefore make a rule appear
to match, miss, and match again even though all observations belong to one
ten-minute market path.

The existing 600-second registration guard prevents duplicate rows after the
fact. It does not give Alpha a stable event identity, and it does not stop raw
candidate transitions from being mistaken for new strategy triggers.

## Chosen Semantics

### Fixed aligned window

Every event belongs to the exchange-aligned ten-minute window containing its
first trigger:

```text
window_start_ms = floor(observed_at_ms / 600000) * 600000
window_end_ms   = window_start_ms + 600000
```

An event that first triggers at `06:34:39` ends at `06:40:00`. It does not end
at `06:44:39`.

### One trigger per rule and direction

The trigger key is:

```text
(symbol, window_start_ms, rule_id, direction)
```

The first raw match inserts the trigger. Later `false -> true` transitions for
the same key are path observations, not new triggers.

The next aligned ten-minute window creates a new namespace and allows the rule
to trigger again.

### One market window, multiple rule triggers

The parent market event is identified by:

```text
(symbol, window_start_ms)
```

It owns the shared market path. Rule triggers are children of that event.

All first-time rule matches are retained. A highest-ranked rule may be used by
the execution layer, but ranking must not delete lower-ranked research
evidence.

When two rules trigger:

- same direction: relation is `Confluence`;
- opposite directions: relation is `Conflict`;
- one rule only: relation is `Single`.

Rules that trigger on the same evaluation snapshot share a simultaneous group
identifier. A rule that first triggers later in the same window attaches to the
existing parent event with its own trigger time and entry price.

### Trigger is durable; raw predicate remains observable

After insertion, the trigger remains active until `window_end_ms`, regardless
of later raw predicate values.

The system continues evaluating every snapshot. Each path point records:

- observation time and current price;
- each triggered rule's current raw-match value;
- raw blocker changes and match transition counts;
- CVD, flow state, depth pressure, value-area position;
- data confidence, execution grade, feed latency, and order-book age;
- per-trigger directional return, MFE, and MAE.

A loss of raw match therefore means "the original premise is no longer true at
this point in the path." It never means "forget the event" or "allow the rule
to trigger again."

### Data quality does not erase an event

Latency and feed quality remain explicit research facts and execution gates.
Once an event exists, degraded data cannot delete or recreate it.

This design does not silently relabel stale data as healthy. Path points retain
their real data-quality fields, and execution remains blocked whenever the
existing readiness gates fail.

## Data Model

The Alpha layer owns event identity and trigger lifecycle. The app layer
orchestrates snapshots and persistence.

```rust
struct AlphaWindowEvent {
    event_id: String,
    symbol: String,
    window_start_ms: i64,
    window_end_ms: i64,
    relation: AlphaTriggerRelation,
    triggers: BTreeMap<AlphaTriggerKey, AlphaWindowTrigger>,
}

struct AlphaWindowTrigger {
    trigger_id: String,
    rule_id: AlphaRuleId,
    stage: AlphaRuleStage,
    direction: MarketDirection,
    triggered_at_ms: i64,
    entry_price: f64,
    simultaneous_group_id: String,
    initial_candidate: AlphaCandidate,
    raw_match_now: bool,
    raw_match_transitions: u32,
    max_favorable_bps: f64,
    max_adverse_bps: f64,
}

struct AlphaWindowPathPoint {
    event_id: String,
    observed_at_ms: i64,
    price: f64,
    trigger_states: Vec<AlphaTriggerPathState>,
    microstructure: RealtimeMicrostructureSnapshot,
}
```

`AlphaCandidate.matched` remains the raw rule predicate for compatibility and
research diagnostics. New trigger/event fields carry durable event semantics.
Consumers must not infer event lifecycle from `matched`.

## Runtime Data Flow

```text
liquidity/K-line snapshot
    -> build features
    -> evaluate raw Alpha candidates
    -> AlphaWindowEventTracker.observe(...)
         - create parent event if needed
         - insert every first-time rule trigger
         - update existing trigger raw states
         - emit path point
    -> select Live/Paper decisions without deleting other triggers
    -> persist trigger rows and shared path
    -> settle all triggers at aligned window_end
```

The tracker is long-lived runtime state. It must not be reconstructed on every
500 ms evaluation.

## Persistence

The existing Alpha event tape should be evolved rather than duplicated:

- change event identity from `signal timestamp + rule + direction` to aligned
  window identity plus child trigger identity;
- end the event at `window_end_ms`, not `signal_ts + five minutes`;
- persist one trigger row per first-time rule trigger;
- persist path rows against the parent event;
- include `raw_match` and blockers for every triggered rule in each path point;
- keep per-trigger entry price, MFE, MAE, and fixed-window settlement;
- preserve append-only CSV behavior and rotate legacy schemas when headers
  change.

Pending state must be persisted so a process restart inside the same window
does not allow an already-triggered rule to fire again.

## Display Semantics

Terminal and decision output must distinguish:

- `RAW MATCH`: predicate truth on this snapshot;
- `TRIGGERED NOW`: first occurrence for this rule/window;
- `ACTIVE EVENT`: trigger already exists and is being tracked;
- `CONFLUENCE` or `CONFLICT`: relationship between triggers in the window;
- `SETTLED`: fixed window ended.

Paper and Research triggers must not be presented as Live Alpha execution.
The heartbeat may report counts and relations, but must not convert a later raw
match into a new Alpha alert.

## Settlement Semantics

Each child trigger settles independently at the parent's fixed
`window_end_ms`, using:

- its own trigger time;
- its own entry price;
- its own direction;
- the shared settlement price at the window boundary;
- its own MFE and MAE measured only after its trigger.

Opposite-direction triggers are both retained as Paper/Research hypotheses and
marked `Conflict`. Whether a real account opens a position is a separate
portfolio/risk decision and does not alter research collection.

## Alternatives Rejected

### Highest-score winner only

Rejected because it discards confluence and conflict evidence. Ranking is an
execution concern, not a research deletion rule.

### One complete event per rule

Rejected because simultaneous rules would duplicate the same market path and
make cross-rule relationships difficult to analyze.

### Debounce or cooldown only

Rejected as the core solution. Debounce can smooth a raw predicate, and
cooldown can suppress duplicate registrations, but neither defines what the
event is. The durable aligned-window trigger identity is the primary fix.

### Stop evaluating after trigger

Rejected because the post-trigger path is the main research evidence. Raw
conditions and data quality must continue to be observed without re-triggering
the strategy.

## Failure and Restart Behavior

- A path write failure does not recreate a trigger.
- Trigger insertion and pending-state persistence must be ordered so restart
  cannot duplicate an acknowledged trigger.
- On restart, restore active events whose `window_end_ms` is still in the
  future.
- Expired restored events are settled or reconciled through the existing
  settlement kernel.
- Missing or stale snapshots are recorded as degraded observations; they do not
  clear active triggers.

## Test Strategy

Focused tests must prove:

1. `false -> true -> false -> true` in one window creates one trigger.
2. A trigger remains active through raw misses until the aligned window end.
3. The same rule can trigger again in the next aligned window.
4. Two simultaneous same-direction rules are both retained as `Confluence`.
5. Two simultaneous opposite-direction rules are both retained as `Conflict`.
6. A later rule match attaches to the existing parent event.
7. Ranking selects a decision without deleting other triggers.
8. Each trigger uses its own entry price and MFE/MAE.
9. Settlement occurs at the aligned boundary, not 600 seconds after trigger.
10. Restart restores trigger identity and prevents re-triggering.
11. Paper/Research triggers remain isolated from Live execution display.
12. Existing storage schemas rotate safely on header changes.

Full verification requires focused Alpha/event/paper tests followed by
`cargo fmt --check` and `cargo test`.

