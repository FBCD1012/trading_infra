# Wall V2 deterministic replay and performance checkpoint

Date: 2026-08-27. Branch: `codex/liquidity-wall-v2`.
Starting commit: `17a4e90`.

## Replay definition

- Fixed BTCUSDT mid price: 65,000 USDT.
- 1,000 bid levels and 1,000 ask levels at 0.1 USDT spacing.
- Deterministic non-uniform background quantities and one qualifying wall on
  each side.
- The byte-determinism test runs the same four-frame replay through two new
  engines and compares the complete serialized V2 API snapshots byte for byte.
- Reconnect validation clears the old identity set and verifies that absence
  after reconnect is not projected as a withdrawal lifecycle event.
- Lifecycle projection tests verify that an identical repeated snapshot emits
  no duplicate event and that real state changes have distinct deterministic
  event IDs.

## Performance method

The release harness warms one engine with 50 updates, then measures 1,000
incremental updates. Each timed sample includes `observe_depth` and construction
of the resulting Wall V2 engine snapshot. Frame generation is outside the timed
section. Every sample contains 1,000 levels per side.

Required gates:

- P95 no greater than 10 ms.
- P99 no greater than 25 ms.

Environment:

- MacBook Pro, Apple M2, 8 cores, 16 GB memory.
- Darwin arm64 25.2.0.
- Rust/Cargo 1.89.0; release profile.

## Red measurement and optimization

The first release measurement failed the P95 gate:

- P50 12.370 ms.
- P95 12.790 ms — failed.
- P99 14.102 ms — passed.

The bottleneck was exact nearest-peer selection: for every topology level, the
implementation sorted every other level before keeping the nearest 50. Because
topology is already ordered by continuous BPS distance, this was replaced by an
exact two-sided cursor that selects the same nearest peers in linear time with
respect to the configured peer count. An equivalence test checks every candidate
position against the original full-distance-sort definition.

## Optimized measurements

Three fresh release runs after optimization all passed:

| Run | P50 | P95 | P99 |
| --- | ---: | ---: | ---: |
| 1 | 1.323 ms | 2.612 ms | 4.203 ms |
| 2 | 1.379 ms | 1.462 ms | 1.748 ms |
| 3 | 1.382 ms | 1.461 ms | 1.640 ms |

The slowest observed post-optimization P95 was 2.612 ms and P99 was 4.203 ms,
both comfortably inside the frozen gates. These are local-machine measurements,
not a universal hardware guarantee; the executable harness remains in the tree
for repeatable release validation.

## Regression evidence

- `cargo fmt --all --check` and `git diff --check` passed.
- `cargo check --workspace --all-targets` passed.
- `cargo test -p trading-runtime --all-targets`: 691 core tests, 5 Wall V2
  terminal tests and 2 deterministic replay tests passed.
- `cargo test -p trading_system`: all root-package suites passed.

## Safety and scope

The optimization preserves candidate mathematics and changes no thresholds,
scores, model artifacts, probabilities or trading authorization. No live process
was started or restarted. Wall V2 remains research-only.
