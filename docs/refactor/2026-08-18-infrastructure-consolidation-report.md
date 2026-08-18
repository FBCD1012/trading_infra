# Infrastructure consolidation verification

## Scope and compatibility

This phase started at `825d098` and consolidated generic filesystem mechanics without changing
model inference, probability arithmetic, settlement timing, CLI text, artifact paths, schemas, or
historical readers.

The resulting ownership is:

- `trading-infra::storage::atomic_file` owns replace/reject-existing byte and text writes plus
  explicit durability levels.
- `trading-infra::storage::atomic_json` owns compact, pretty, and durable pretty JSON bytes.
- `trading-infra::storage::csv` and `managed_csv` own CSV quoting/parsing, headers, append order,
  rotation policy, path synchronization, and create-new initialization.
- `trading-infra::process_lock` owns advisory, exclusive sentinel, recoverable PID, and expiring
  sentinel locks.
- Runtime and research callers retain only their protocol-specific paths, rows, identities,
  lifecycle decisions, and error context.

The root `storage::csv`, `storage::csv_writer`, and `storage::atomic_json` compatibility routes were
removed. Architecture tests reject their reintroduction. Storage rotation now shares the same
path-lock infrastructure under a separate rotation key, preserving the existing two-level
writer/rotation synchronization contract.

## Source measurements

The stable measurement command is
`python3 scripts/refactor_metrics.py --baseline <revision> --format json` using
`refactor-source-metrics.v1`.

| Measure | Phase start | Current | Change |
| --- | ---: | ---: | ---: |
| Production Rust lines | 118,161 | 118,154 | -7 |
| Raw Rust lines | 148,922 | 149,204 | +282 |
| Production files above 800 lines | 33 | 32 | -1 |
| Tracked shell lines | 5,573 | 5,573 | 0 |

The phase raw Rust diff is 1,687 added and 1,404 deleted lines. The positive raw count is caused by
the new infrastructure behavior tests and architecture guards; inline and standalone tests are
excluded from the production metric. The production gate is therefore satisfied, narrowly but
honestly: the phase did not merely move wrappers and production source did not grow.

Against the recovery tag `pre-refactor-20260817`, production Rust is now 118,154 versus 120,894
(-2,740), raw Rust is 149,204 versus 151,795 (-2,591), oversized production files are 32 versus 43
(-11), and tracked shell lines are 5,573 versus 5,875 (-302). The final 25% project reduction target
is not yet met.

## Residual mechanics audit

The remaining `create_new` and temporary-file mechanics outside `trading-infra` are deliberate
protocol owners, not generic compatibility wrappers:

- `liquidity/depth_compact_archive.rs` performs a verified two-file gzip/manifest transaction with
  crash recovery and immutable partition conflict checks. It must remain one domain transaction
  until a multi-file transactional storage primitive is designed and tested.
- `research/ten_minute_m4/recovery_artifact.rs` streams one immutable recovery ledger and rejects an
  existing target. Moving it would require a separately approved memory/streaming contract.

All other search hits for lock structs, CSV initialization, and atomic temporary creation are the
documented `trading-infra` owners.

## Dependency and behavior verification

- `trading-runtime` has no normal dependency on `trading-research`.
- `trading-core` has no normal dependency on infra, runtime, or research.
- M0, M2, M3, M4, Path Risk, Crowd Entry, Archive, App, Liquidity, and Settlement compatibility
  suites passed with their existing golden schemas and fixed behavior.
- `cargo fmt --check` passed.
- `cargo check --workspace --all-targets` passed.
- `cargo test --workspace --all-targets --quiet` passed in 311.39 seconds, including 825 root unit
  tests, 74 startup-script tests, and all workspace integration targets; four large historical
  research tests remained intentionally ignored.
- `cargo build --workspace --release` passed in 126.38 seconds. `trading_system` is 28,231,184
  bytes (`ff3269f0ca430ea6b62f4779e0d82abf085b9b97860d6c3b642409594d1d5335`) and
  `trading_research` is 28,227,184 bytes
  (`74d267360be3925ccd801fb2d8ad7680a6c57ff5f985aa191c587263a06c0acf`).
- `git diff --check` passed.

The phase changes structure and filesystem ownership only. It does not alter strategy behavior,
probability outputs, fixed-seed Monte Carlo arithmetic, or trading authorization.
