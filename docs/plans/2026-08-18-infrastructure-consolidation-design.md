# Persistence and Process-Lock Infrastructure Consolidation Design

## Context

The project-structure refactor has established crate and module boundaries, but production source
reduction is still modest. Repeated atomic file writes, JSON serialization wrappers, CSV header
management, and process-lock implementations remain spread across runtime and research modules.
This phase consolidates those deterministic facilities before attempting the larger shared OOS
lifecycle extraction.

The migration must not change model inference, settlement rules, CLI output, artifact paths,
CSV/JSON schemas, serialized bytes, or historical readers.

## Considered approaches

### Layered infrastructure primitives — selected

Place explicit atomic-file, managed-CSV, and process-lock primitives in `trading-infra`. Preserve
the meaningful semantic differences between replace/no-replace writes, CSV rotation policies, and
the three lock types. Migrate callers incrementally and delete each local implementation as soon as
its compatibility tests pass.

This approach produces reusable ownership without hiding protocol choices in a generic framework.

### Generic durable-store framework — rejected

A generic store could combine serialization, schema validation, locking, recovery, and append
behavior. It promises more superficial reuse but would make caller-specific persistence semantics
implicit and increase the risk of accidental schema or durability changes.

### Model-family OOS base classes — deferred

Model-specific lifecycle bases would reduce M2/M3/M4/Lead5m/Path Risk duplication but would leave
App and Liquidity storage duplication untouched. Shared deterministic infrastructure is the safer
prerequisite for that later phase.

## Architecture

`trading-core` remains responsible for pure probability types, identity hashing, and model-neutral
data structures. Filesystem ownership moves to `trading-infra`:

- `storage/atomic_file.rs`
  - atomic bytes and text writes;
  - explicit replace or reject-existing policy;
  - optional file durability;
  - unique same-directory temporary files and failure cleanup.
- `storage/atomic_json.rs`
  - compact, pretty, and pretty-with-trailing-newline serialization;
  - delegates all filesystem behavior to `atomic_file`.
- `storage/managed_csv.rs`
  - exact header creation and validation;
  - explicit legacy-rotation policies;
  - escaped single-row and batch append;
  - path-scoped in-process synchronization.
- `process_lock.rs`
  - advisory OS file lock;
  - exclusive sentinel lock;
  - recoverable PID lock with verified stale-owner recovery.

The three lock semantics remain separate types. There is no universal lock mode enum and no
automatic stale recovery outside the recoverable PID lock.

## Data flow

Callers continue to build model-specific records and serialized structures. They pass only bytes,
serializable values, CSV fields, headers, and explicit policies into infrastructure primitives.
Infrastructure owns filesystem mechanics but does not know model versions, settlement states,
feature names, probability values, or research readiness.

Migration order:

1. Add infrastructure primitives and byte/behavior golden tests without changing callers.
2. Migrate Path Risk atomic writes, CSV setup, and recoverable PID lock.
3. Migrate command and archive atomic-write wrappers.
4. Migrate M2/M3/M4/Lead5m OOS locks according to their existing semantics.
5. Move the root managed CSV implementation into `trading-infra` and update App/Liquidity callers.
6. Delete compatibility forwarding and add architecture guards against new local implementations.

## Compatibility and error handling

- Existing paths, schemas, field order, JSON whitespace, and trailing-newline behavior are frozen.
- Reject-existing writes must never replace an existing target.
- A failed atomic write removes only its temporary file and never removes the prior target.
- CSV rotation occurs only under an explicit caller-selected policy.
- Advisory and sentinel locks are never deleted as stale PID locks.
- PID-lock recovery happens only after verifying that the recorded process is not alive.
- Callers retain their existing user-facing error context; infrastructure errors add path context
  without changing successful CLI output.

## Testing

Test-first migration locks down:

- compact, pretty, and durable JSON bytes;
- trailing newline behavior;
- replace and reject-existing semantics;
- temporary-file cleanup after failure;
- exact CSV headers, escaping, append order, and each rotation policy;
- advisory lock conflict/reopen behavior;
- sentinel lock conflict/drop behavior;
- live and stale PID lock behavior;
- byte-for-byte Path Risk, M2/M3/M4, Lead5m, Archive, App, and Liquidity compatibility;
- architecture boundaries and absence of targeted local implementations;
- complete workspace regression.

## Completion gates

The phase is complete only when:

- targeted local atomic-write, CSV setup, and custom lock implementations are removed;
- production source has a net reduction rather than an abstraction-driven increase;
- all golden, focused, architecture, script, and workspace tests pass;
- probability output, directions, settlement results, schemas, and historical loading are
  unchanged.

The expected first-phase net reduction is approximately 250–600 production lines. The following
shared OOS lifecycle phase should provide the larger reduction.
