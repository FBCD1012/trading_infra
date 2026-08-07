# Runtime Stability Hardening Design

**Goal:** Restore uninterrupted market-price and Poly output while making Settlement maintenance, market-data warmup, liquidity health, and operational reports safe for long-running production use.

**Scope:** Settlement online retention and offline compaction, Binance seed recovery, time-correct volume profiles, liquidation freshness/reconnect behavior, and daily/risk report persistence. Alpha rules and Poly/Fair/Fusion probability or governance logic are explicitly out of scope.

## Chosen Architecture

Settlement maintenance is split into two paths:

- The live runtime performs only bounded, index-backed retention batches and passive WAL checkpoints. It never runs `quick_check`, builds a large index, performs an unbounded count/delete, or runs `VACUUM` during startup or the market-data loop.
- A separate `settlement-maintain` command runs while the service is stopped. It creates maintenance indexes, deletes expired rows in committed batches, runs `quick_check`, checkpoints WAL, and runs `VACUUM` only when explicitly requested with `--compact`.

If the live database does not yet contain the maintenance indexes, online cleanup skips the cycle and reports an actionable degraded status. Startup remains available and does not attempt an expensive migration. Health fields that cannot be obtained cheaply are reported as deferred or unknown rather than triggering a full-table scan or returning a misleading zero.

## Settlement Data Flow and Safety

The offline maintenance order is:

1. Resolve the exact configured database path and verify that no active writer is present.
2. Create indexes for acknowledged-result retention and shadow-comparison retention.
3. Delete eligible rows in fixed-size transactions and print cumulative progress.
4. Run `PRAGMA quick_check`.
5. Run an explicit WAL checkpoint.
6. Run `VACUUM` only with `--compact` and only after reporting disk-space and downtime requirements.

Online retention deletes only acknowledged terminal tasks and old shadow rows. Lock contention ends the current maintenance cycle without retrying inside the transaction. The next scheduled cycle can continue later. No maintenance failure is allowed to block Binance, liquidity, Poly, or terminal output.

## Binance Seed Recovery

The main runtime and liquidity engine use one retry policy: 1, 5, 15, 30, and 60 seconds, followed by continued 60-second retries. Each independently seeded source remains explicitly unready after failure while websocket and unrelated sources continue operating. Successful recovery merges 1m, 5m, 15m, spot, and open-interest seed data without restarting the process.

Diagnostics expose the source, attempt number, most recent error, and next retry. A failed seed cannot hold the primary output loop in a waiting state.

## Volume Profile Windows

Raw aggregate trades are folded into current-minute volume buckets. At most 24 hours plus the current partial minute are retained. The 1h, 4h, and 24h profiles are computed from those buckets and each profile owns its coverage calculation.

Readiness requires the requested window's own elapsed coverage. A shorter warmup cannot mark a longer profile ready. Incomplete profiles report their actual coverage duration and remain unavailable to Alpha confirmation while the basic market display continues.

This changes storage from a market-activity-dependent 20,000-trade limit to a deterministic time horizon of roughly 1,440 completed minute buckets.

## Liquidation Health

The configured liquidation idle timeout drives both freshness reporting and websocket reconnect timing. Health exposes observed, fresh, age, and the most recent reconnect reason. Missing or stale liquidation data degrades only the liquidation component; it does not relabel other feeds or block baseline order-book and trade readiness.

## Daily and Risk Reports

The watcher passes explicit dated output paths to both report commands. Standard error is captured and persisted to `report_failures/*.error` with command, timestamp, exit status, and actual error text. A successful rerun removes the corresponding stale failure record.

Report failures never terminate the research or live-data workflow. Tests execute the command boundary with controlled fixtures rather than only searching the shell source for expected strings.

## Configuration and Error Handling

Configuration validation remains at `Config::load` and rejects invalid durations, retention/batch limits, empty required paths, and duplicate Alpha stage ownership. It does not change strategy thresholds.

Every background recovery or maintenance task reports structured source-specific state. Errors are isolated at the owning layer:

- `settlement/*`: persistence and maintenance state;
- `app/*`: task orchestration only;
- `liquidity/*`: seed, aggregation, and feed health;
- `scripts/*`: scheduling and report failure artifacts.

## Verification

Implementation uses test-driven development. Focused tests must prove:

- cleanup query plans use the retention indexes;
- deletes are bounded, repeatable, and safe under lock contention;
- startup does not execute `quick_check`, `CREATE INDEX`, `VACUUM`, or full-table health counts;
- Settlement failure does not prevent the market/Poly loop from starting;
- all seed sources continue retrying and merge after recovery;
- 1h, 4h, and 24h minute-bucket profiles have independent coverage;
- the configured liquidation timeout controls both health and reconnect;
- daily/risk reports write explicit artifacts and preserve real stderr on failure.

Final verification runs focused tests first, then `cargo fmt --check`, `cargo test --all-targets`, and shell syntax/behavior tests. Before running `--compact` against the existing 11 GB database, the operator receives explicit disk-space and downtime requirements; the command is not run automatically.
