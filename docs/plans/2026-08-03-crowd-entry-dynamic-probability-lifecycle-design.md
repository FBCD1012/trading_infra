# Crowd Entry Dynamic Probability Lifecycle Design

## Goal

Evolve only the isolated Crowd Entry research command from immediate,
score-driven registration into a market-event-driven lifecycle. The engine must
represent every directional judgment as a probability, optionally re-run a
paired Monte Carlo comparison when a material opposite event appears, and start
the official ten-minute settlement clock only when a formal signal is released.

The command remains research-only. It produces advice for manual event-contract
testing and never places an order.

## Non-goals

- Do not change Alpha, Edge, Paper, Live, Polymarket, Binance ten-minute pricing,
  shared settlement rules, liquidity collection, or startup scripts.
- Do not introduce a fixed confirmation delay.
- Do not infer actual retail positions or institutional identity.
- Do not manufacture a probability when Monte Carlo inputs are not ready.
- Do not rewrite a formal signal after it has been frozen.

## Core Semantics

Time does not confirm a Crowd Entry signal. Market evidence does.

An initial retail-crowding observation creates a candidate. A candidate can be
confirmed in its original direction, reviewed after a material opposite event,
cancelled when its market structure disappears, or remain unresolved without
ever producing a formal signal. Only a formal signal creates a settlement
sample.

The formal signal freezes:

- direction;
- first valid aggregate-trade price at the signal boundary;
- signal timestamp `T0`;
- target timestamp `T0 + 600_000ms`;
- model and protocol versions;
- the probability estimate that justified release.

Settlement uses the first valid aggregate trade at or after `T0 + 600_000ms`.
Later opposite evidence is path research and cannot modify the frozen sample.

## Full Probability Protocol

The Crowd Entry protocol must not calculate or persist directional scores.
`long_score`, `short_score`, point contributions, score thresholds, and score
history are removed from the new protocol.

Raw measurements remain auditable inputs:

- aggressive buy and sell acceleration;
- CVD and its change;
- current price and price response;
- depth pressure, withdrawal, refill, and absorption;
- open-interest change when available;
- entry-zone geometry and distance;
- trade-reservoir and residual-history diagnostics.

Directional outputs are probabilities:

- `p_crowd_long`;
- `p_crowd_short`;
- `p_crowd_inactive`;
- `p_up_600s`;
- `p_down_600s`;
- path mechanism probabilities;
- probability intervals and between-batch stability.

These probabilities come from simulated path counts and mutually exclusive
classifications. Scores must never be normalized and relabelled as
probabilities. Until forward settlements support calibration, every external
surface labels them `Monte Carlo model probability; empirically uncalibrated`.

## State Planning

The lifecycle is engine state planning, not a prediction model:

```text
IDLE
  -> CANDIDATE
       -> FORMAL_FROZEN
       -> CONFLICT_REVIEW
       -> DATA_HOLD
       -> CANCELLED

CONFLICT_REVIEW
  -> FORMAL_FROZEN(original)
  -> FORMAL_FROZEN(opposite)
  -> CANDIDATE
  -> DATA_HOLD
  -> CANCELLED

FORMAL_FROZEN
  -> SETTLED
```

### Candidate Creation

A candidate requires valid price, fresh depth, sufficient aggregate trades and
residual history, and price interaction with a structural entry zone. A base
Monte Carlo estimate supplies long, short, and inactive crowd probabilities.

If one crowd direction and its corresponding 600-second settlement direction
already satisfy the configured probability and stability boundaries, and no
material opposite event exists, the engine releases the formal signal
immediately. There is no waiting period.

If the probability estimate is ready but not decisive, the candidate remains
observable. If the input is not ready, no candidate probability is published.

### Structural Cancellation

A candidate has no timer. It is cancelled when evidence shows that the setup no
longer exists, including:

- both crowd directions return to the uncertainty region;
- price leaves the relevant entry structure and the flow impulse dissipates;
- neither original nor opposite transmission appears;
- a feed gap makes the candidate path discontinuous and unrecoverable.

Cancellation produces no formal signal and no settlement sample.

### Data Hold

A recoverable data interruption moves an unresolved candidate into `DATA_HOLD`.
The state is preserved, no probability is recalculated, and recovery itself is
not a signal. The terminal emits only transition edges, not one line per
snapshot.

## Material Opposite Events

An opposite event is a new market-structure edge, not a per-tick score flip. It
can be formed by a probability jump together with observable transmission such
as:

- opposite aggressive-flow acceleration;
- CVD reversal or collapse of the original CVD impulse;
- price reclaiming or losing the crowd entry zone;
- opposite absorption, depth migration, or liquidity refill;
- an OI/price combination consistent with opposite crowd activation;
- failure of the original flow impulse to move price as expected.

Each structural episode has a stable `reverse_event_id`. One episode can invoke
one conflict review. Probability noise inside the same episode only updates the
path journal. A second review requires the original structure to recover and a
new opposite edge to form.

## Paired Conflict-Review Monte Carlo

When a material opposite event occurs before formal release, persist:

- `S_before`: the latest candidate input immediately before the edge;
- `S_after`: the first valid input that contains the edge.

Run both inputs over a fresh, full 600-second potential signal horizon with the
same random stream. Common random numbers make the difference primarily reflect
the changed market state rather than seed noise.

The comparison reports:

- original-direction continuation probability;
- direct counter-crowd probability;
- liquidity-sweep-then-reversal probability;
- unresolved probability;
- new UP and DOWN probabilities;
- probability migration from `S_before` to `S_after`;
- per-batch interval and direction agreement.

The initial research boundaries are configuration, not hard-coded truth:

- conservative selected-direction probability above 55%;
- selected direction ahead by at least 8 percentage points;
- opposite-event migration of at least 8 percentage points when flipping;
- at least 80% of simulation batches agree on direction;
- observed price response supports the selected direction.

Every boundary and model version is written with the record. Forward data can
later calibrate these values without changing the lifecycle protocol.

Conflict-review outcomes are:

- opposite accepted: release the opposite formal signal now;
- original retained: release the original formal signal now;
- unresolved: return to candidate observation;
- structure invalid: cancel the candidate.

## Formal Freeze and Later Path Events

Formal release is the only point at which the existing single-active-contract
settlement machinery is armed. The contract receives a new `signal_id`, current
valid trade price, current timestamp, and exactly 600 seconds.

After release, later opposite evidence may run a path-risk calculation for
research display, but it must not:

- flip the current formal direction;
- change `T0`, entry price, or target;
- overwrite the frozen Monte Carlo estimate;
- create a second settlement sample for the same signal.

## Storage and Isolation

The command remains `crowd-entry-forecast` and only reads shared liquidity
snapshots and exchange inputs. New lifecycle data lives exclusively under its
configured Crowd Entry output directory:

```text
candidate_events.jsonl
probability_paths.jsonl
formal_signals.jsonl
path_events.jsonl
settlements.jsonl
runtime_state.json
```

The existing isolated SQLite settlement kernel may remain the durable scheduler,
but the new protocol has versioned payloads and must not write new rows into
Alpha, Edge, Paper, Live, Polymarket, or other probability files.

`runtime_state.json` is written atomically and contains only the unresolved
candidate or frozen formal signal needed for restart. Restart behavior is
idempotent by `candidate_id`, `reverse_event_id`, `signal_id`, and
`settlement_id`.

Old score-bearing CSV and settlement data remain immutable legacy research.
They are not silently migrated, overwritten, appended to, or interpreted as the
new probability protocol.

## Data Readiness and Degradation

Required inputs are valid trade price, fresh aggregate-trade flow, fresh depth,
and sufficient residual history. Open interest is optional. Missing or stale OI
widens the reported uncertainty and records an `oi_missing` diagnostic; it does
not block an otherwise valid estimate.

When required input is not ready, the terminal prints concrete progress once per
meaningful change, for example:

```text
[data preparation] aggregate trades 143/300; residual history 72/200
```

No placeholder 50/50 probability is generated.

If the settlement boundary has no valid trade, the kernel waits for the first
valid post-boundary trade and records the settlement lag. It does not change the
target timestamp.

## Terminal Contract

The terminal is transition-driven. It emits data preparation, candidate,
opposite review, formal signal, later path event, settlement, and exit events.
It does not print repeated pause/recovery lines or directional scores.

Example:

```text
[candidate] retail long 68.4%; retail short 24.7%; inactive 6.9%
[opposite review] DOWN 56.9%; migration +17.5pp; unresolved
[formal signal] DOWN 56.9%; entry 63420.50; settles in 600s
[path event] sweep-reversal probability 18.2% -> 37.5%; formal signal frozen
```

Raw measurements may be shown next to probabilities for audit, but are never
summed into a score.

## Verification

Focused tests must prove:

- no new Crowd Entry type, config field, record, terminal line, or settlement
  payload contains a directional score;
- crowd and path probabilities are finite, bounded, and conserve probability;
- input-not-ready never creates a placeholder probability;
- an immediately decisive original direction releases without a time delay;
- a material opposite edge invokes exactly one paired comparison;
- common-random-number comparisons are deterministic;
- original, opposite, unresolved, and cancelled conflict outcomes transition
  correctly;
- unresolved candidates can end without a formal signal;
- formal release starts a new full 600-second horizon at its own timestamp and
  price;
- later path conflicts cannot mutate a frozen formal signal;
- required-data hold and recovery log only state edges;
- OI degradation is non-blocking and widens uncertainty;
- restart restores one candidate or formal signal without duplicate records;
- first-post-boundary settlement is idempotent;
- all new output stays inside the Crowd Entry directory;
- the independent process exits on the first Ctrl-C;
- focused tests, full Rust tests, formatting, release build, CLI help, and a
  scope diff all pass without touching another strategy.
