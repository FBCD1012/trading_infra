# Crowd Entry Signal-Relative Ten-Minute Settlement Design

## Goal

Change only the isolated Crowd Entry crowding strategy so each research contract
settles after a full ten-minute horizon measured from its first valid trigger.
The contract freezes its trigger price at `T0` and settles on the first aggregate
trade at or after `T0 + 600_000ms`.

This change must not modify Alpha, Binance ten-minute pricing, probability
strategies, Polymarket, the shared liquidity service, or any other settlement
lane.

## Approved Contract Semantics

- `T0` is the timestamp of the first valid Crowd Entry registration while no
  Crowd Entry contract is active.
- `baseline_price` is the frozen Crowd Entry signal price at `T0`.
- `target_ts_ms = T0 + 600_000`.
- The settlement evidence is the first aggregate trade at or after
  `target_ts_ms`, subject to the existing maximum-lag rule.
- `UP` means `settlement_price > baseline_price`.
- `DOWN` means `settlement_price < baseline_price`.
- Equality remains flat/undecided according to the existing Crowd Entry result
  schema; it must not be forced into UP or DOWN.

## Lifecycle State Planning

Crowd Entry owns one active research contract at a time.

1. While disarmed, the first valid Crowd Entry signal creates and freezes one
   contract.
2. During the following 600 seconds, later observations never create another
   Crowd Entry contract and never rerun Monte Carlo.
3. Later same-side evidence is path/resonance data. Later opposite-side evidence
   is path/conflict data. Neither can replace the frozen decision.
4. The active contract is released only after its settlement lifecycle becomes
   terminal or expires under the existing lag policy.
5. Once released, Crowd Entry rearms and the next valid signal may create the
   next full ten-minute contract.

This is state planning, not a predictive model.

## Identity and Persistence

The Crowd Entry contract identity is anchored to the signal-relative horizon:

```text
contract_id = Crowd Entry namespace + T0 + (T0 + 600_000)
```

The existing isolated SQLite settlement database remains the durable source for
pending frozen payloads. On restart, the runtime restores the same contract ID,
signal timestamp, target timestamp, baseline price, seed, entry zone, adverse
zone, and frozen probabilities. Restoration resumes path tracking and must not
append a second forecast/probability row or rerun simulation.

The in-memory state engine must distinguish an active restored contract from an
unregistered runtime. A wall-clock bucket must not be used to decide whether a
new contract may register.

## Monte Carlo Boundary

Monte Carlo remains isolated inside Crowd Entry and continues to consume the
local 60-second aggregate-trade reservoir.

For a newly registered contract:

- simulation start price is the frozen signal price;
- event-contract baseline is the same frozen signal price;
- simulation target is exactly `T0 + 600_000`;
- the simulated horizon is therefore a full 600 seconds;
- long/short/inactive crowd probabilities remain separate from UP/DOWN event
  probabilities;
- the first successful estimate remains frozen for the contract.

No fallback probability or readiness-gate weakening is allowed.

## Settlement and Path Observation

The existing Crowd Entry settlement kernel continues to select the first
post-boundary aggregate trade and enforce maximum lag. Only the Crowd Entry
payload timing and baseline semantics change.

Path observation continues until the active contract target. Entry-zone touch,
direction activation, adverse-zone touch, reclaim, settlement relation, and
path mechanism remain separate observations. A later signal is never treated
as a new contract trigger while the active contract is in flight.

## Records and Terminal Display

Crowd Entry output must explicitly label the new semantics:

- `触发基准` instead of `本轮开盘`;
- `触发后十分钟` instead of a wall-clock ten-minute bucket;
- countdown to `T0 + 600s`;
- frozen signal timestamp and settlement timestamp;
- frozen long/short/inactive probabilities and separate UP/DOWN probabilities.

Old wall-clock Crowd Entry samples must not be silently mixed with the new
signal-relative samples. Any incompatible Crowd Entry-only CSV schema is
versioned or rotated through the existing append-safe migration policy. Other
strategy outputs are untouched.

## Error Handling

- Reject negative or overflowing signal-relative timestamps.
- Reject payloads whose target is not exactly 600 seconds after their signal.
- Reject restored payloads whose identity, baseline, target, or adapter version
  changed.
- Preserve explicit late/invalid settlement behavior.
- Do not rearm merely because a snapshot is incomplete or the process restarts.
- Continue surfacing feed health separately from strategy lifecycle state.

## Verification

Focused tests must prove:

- a signal at an arbitrary timestamp settles exactly 600 seconds later;
- UP/DOWN compares settlement price with frozen signal price;
- a signal at a wall-clock boundary receives the same 600-second horizon;
- later signals during an active contract do not invoke simulation or register
  another contract;
- same-side and opposite-side observations still update path evidence;
- terminal settlement rearms Crowd Entry for the next valid signal;
- restart restores the same pending signal-relative contract exactly once;
- old wall-clock payloads cannot be interpreted as new signal-relative data;
- the CLI labels the baseline and horizon correctly;
- no diff touches non-Crowd-Entry strategy behavior or shared liquidity timing.

Full verification includes focused Crowd Entry tests, CLI help, formatting,
the complete Rust test suite, and an explicit scope diff.
