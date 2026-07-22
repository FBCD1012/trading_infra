# Research And Freeze Hardening Design

## Goal

Make forward microstructure discovery and frozen validation trustworthy under CSV rotation, feature upgrades, process restarts, concurrent launchers, and long-running storage pressure without changing Alpha, Paper, or Live strategy behavior.

## Scope

This change covers four boundaries:

1. Archive-aware forward-window input and explicit window completeness.
2. Versioned frozen candidate identity, ranked nomination, rejection, and aggregate block-bootstrap confidence.
3. Discovery/freeze fault isolation, single-writer freeze state, and fail-closed configuration loading.
4. Background storage rotation and bounded pending-markout checkpoints.

Large module splits are intentionally deferred until the evidence path is stable.

## Input Architecture

The forward reader discovers the active markout CSV plus numbered gzip archives. It streams rows, parses only rows potentially relevant to the requested time range, and deduplicates by observation lineage. The reader returns both records and a coverage manifest.

The manifest records:

- requested window start and end;
- earliest and latest eligible sample time;
- source files read;
- eligible 600-second settlement rows;
- distinct 10-minute blocks;
- whether the active/archive set can cover the requested window.

A forward window is valid only when its source history spans the requested start and end and all included markouts satisfy schema, confidence, execution-grade, and lag gates. An incomplete window still produces a diagnostic report but must not update discovery or frozen validation state.

## Frozen Candidate Identity

`CandidateSignature` additionally binds:

- schema version;
- feature version;
- event-cluster gap;
- horizon and payout, which already exist.

Changing any bound value creates a new hash and therefore a new candidate. Existing configured candidates remain immutable.

## Nomination And Retirement

Qualified discoveries are sorted deterministically by:

1. positive confidence lower bound;
2. edge versus baseline;
3. positive-edge window ratio;
4. independent sample count;
5. condition hash as a final stable tie-breaker.

Candidates are rejected after the configured review observation floor when their aggregate edge confidence upper bound is below zero, or when their positive-edge-window ratio and aggregate edge both fail configured rejection thresholds. Rejected candidates remain in the audit state but no longer consume an active slot.

No status transition writes Alpha configuration or registers Paper/Live rules.

## Confidence Calculation

Per-window CI minima are removed. Each metric carries independent 10-minute block payoff summaries for condition and edge. Frozen state accumulates those blocks and recomputes deterministic block-bootstrap confidence across the complete post-freeze validation sample.

The review gate uses aggregate condition and edge lower bounds. Rejection can use the aggregate edge upper bound only after the minimum review observation floor.

## Runtime Reliability

Discovery output is the primary watcher action. Freeze update runs as a separately handled step: failure records a warning/SLO and leaves the watcher alive.

Freeze state update holds a process-wide file lock across load, apply, and atomic persist. Duplicate windows remain idempotent. Window IDs are also checked against stored start/end boundaries so a reused ID with different metadata fails closed.

Runtime commands that accept `--config` fail when the file is missing or invalid. They do not silently substitute `Config::default()`.

## Storage

Microstructure CSV rotation and gzip move to the existing `StorageMaintenance` worker. The sampling loop only enqueues maintenance.

Pending markouts keep an in-memory dirty flag and checkpoint at a bounded interval, with forced persistence after due settlements and on controlled shutdown where available. The design accepts a small bounded restart replay window in exchange for avoiding repeated full-file rewrites.

Frozen reports contain a compact per-window update and candidate summaries, not the complete cumulative state. The state remains the canonical audit ledger.

## Tests

- Active CSV plus gzip archive reconstructs a rotated window.
- Missing archive marks the window incomplete and blocks state mutation.
- Feature-version changes produce different candidate hashes.
- Nomination selects strongest candidates, not hash order.
- Negative candidates retire and free active slots.
- Aggregate bootstrap can qualify stable evidence despite one weak window.
- Reused window ID with changed boundaries fails.
- Freeze failure does not terminate the discovery watcher.
- Concurrent updates serialize through the state lock.
- Config parse errors fail startup.
- Storage rotation is enqueued rather than run synchronously from sampling.
- Pending checkpoints are bounded and restart-safe.

## Non-Goals

- No automatic Paper or Live registration.
- No strategy threshold changes.
- No Polymarket or Alpha rule behavior changes.
- No broad file/module split in this batch.
