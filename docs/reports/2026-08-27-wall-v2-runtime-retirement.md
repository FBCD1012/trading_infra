# Wall V2 checkpoint: retire the V1 detector and mutable state

Date: 2026-08-27. Branch: `codex/liquidity-wall-v2`.
Base/recovery commit: `ab5cecc694ca22e5ad911c06ff9154a61ed3c7ae`.

## Implemented in this checkpoint (Task 10, first part)

- Removed V1 fixed-USDT bucket detection, whole-search median wall thresholds,
  and fixed-band largest-wall generation from the live liquidity map.
- Removed the V1 composite spoof/absorption score classifier from the monitor.
- Removed `WallStateStore` and its runtime load/apply/save lifecycle. V1 state
  schemas and a strict, read-only loader remain available for historical audit.
- Retained candle-derived structure levels, best quotes, visible depth amounts,
  trade flows, and non-wall depth diagnostics. Legacy wall event/band collections
  are empty, not populated with synthetic V2 scores.
- On the next watch startup, an existing V1 state file is copied to a unique
  sibling archive without interpreting its contents. The copy is synced and
  byte-verified before the source is removed. Failure emits a warning and does
  not stop the liquidity service. Until a verified durable archive exists the
  source is retained; a post-removal directory-sync failure still leaves that
  archive recoverable. Neither file is used to initialize V2 identities.
- Kept legacy config fields readable. They no longer control V1 wall detection;
  V2 thresholds remain controlled by the validated `wall_v2` configuration.

No live process was restarted, no actual historical state was archived/deleted,
and no model artifact, probability formula, or trading authorization changed.

## Verification and test changes

The retirement guard initially failed against the running V1 state owner. The
raw-depth/no-V1-wall test initially failed because the old detector emitted walls.
The read-only architecture guard initially failed against the mutable V1 store.
The new archival failure test initially failed due to the missing startup helper.

Retired tests were specific to the removed V1 classifier and persistence clock;
they are not evidence for V2. Historical identity/default/serialization tests,
byte-preserving archive tests, no-fabricated-wall tests and the existing strict
V2 lifecycle tests cover the new boundary.

Normal recorder-drain tests now inject sufficient available disk, using the same
existing test probe as the low-disk tests. This avoids making normal-drain results
depend on the developer machine's free space. The production 15 GiB threshold
and low-disk pause assertions are unchanged.

Final checks passed:

- `cargo fmt --all --check` and `git diff --check`.
- `cargo check --workspace --all-targets`.
- Runtime library: 689 passed (local test listeners required sandbox permission).
- Architecture boundaries: 157 passed; liquidity integration: 16 passed.
- V2 storage: 8 passed; V2 core protocol: 5 passed.

This is focused regression, not `cargo test --workspace --all-targets` or live
release validation. Review was performed in the current session, without a
sub-agent, per the user's request.

## Still pending — this is not a release completion report

- Audit/migrate `liquidity_signals` pinned high-signal helpers and the local
  `liquidity/runtime.rs` terminal/JSON watch paths. They still contain historical
  V1 presentation/selection code, even though V2 HTTP consumers are integrated.
  Empty live V1 bands prevent the retired wall detector from producing a signal;
  this must not be mistaken for a complete V2 terminal migration.
- Finish Task 10 only after all supported live display/signal callers use V2.
- Task 11: byte-deterministic 1000-level replay and P95/P99 measurements.
- Task 12: full workspace tests, script regressions, release build and two-hour
  research-only dry-run with at least 12 completed windows.

Disk had about 12 GiB available during verification, below the configured V2
recording floor. Deployment must verify actual free space and persistence health;
do not lower the protection threshold or claim data collection is active merely
because the engine is alive.

Rollback this checkpoint independently before restarting a released runtime.
Never remove archived state, permanent V2 partitions, or research artifacts as
part of a code rollback.
