# Fast durable shutdown implementation plan

Goal: Ctrl-C stops this workflow's owned processes promptly without deleting evidence or waiting for a new full-hour wall compression pass.

Architecture: reuse existing checksummed wall staging and prior-run recovery. Add an explicit checkpoint shutdown for the live recorder; keep synchronous archive shutdown for offline users. Checkpoints remain unpublished until the next startup recovery verifies and publishes them. Do not create detached daemons. Reuse the existing parallel process-tree stop helper with an opt-in quiet mode.

## Tasks

1. Add recorder regression: checkpoint shutdown retains topology/lifecycle staging and no final manifests; a subsequent run recovers identical records. Keep legacy finalizing shutdown tests. Test sync/checkpoint failure propagation.
2. Implement durable checkpoint entry points in `liquidity_wall_storage.rs`; Runtime `DepthAnalysisState::finish` uses checkpoint shutdown. Record shutdown start/end/stage timing in Trace. Preserve all existing schemas and source gates.
3. Add launcher test with two slow-draining owned children: TERM both promptly, complete in max rather than sum; shared producer untouched; no repetitive newline status. Add quiet mode to `scripts/lib/process_tree.sh`, opt in from fixed-joint launcher.
4. Run focused tests, Rust workspace check, script lifecycle tests, release build. Do not start or stop real collection during verification. Report residual limits: an already-running archive operation and actual disk sync can still take time; next startup performs pending archive recovery.

Existing dirty/untracked project data and v4/v5 OOS generations are not modified. No commit/push without user request.

## Verification record

- Added failing launcher regression: the original serial shutdown did not notify the source before consumer drain completed. Parallel shutdown passes; two 3-second mock drains finished in 4.08 seconds including shell polling/signal delivery overhead.
- Fourteen no-network launcher tests pass, including real PTY redraw (only the completion adds a newline), repeated interrupts, reuse, cooldown and failure cleanup. Five process-tree tests pass.
- Three storage checkpoint tests pass: FIFO drain/restart round-trip and idempotence; missing staging rejected; worker checkpoint failure propagated with path/cause intact. Legacy archive shutdown remains covered.
- Runtime checkpoint regression failed against the old finalization call and passes with checkpoint shutdown. `cargo test -p trading-runtime -- --test-threads=2` passes (832 tests, 8 explicitly ignored live/stress cases).
- `cargo check --workspace --all-targets`, changed Rust formatting, shell syntax and `git diff --check` pass.
- Final `cargo build --release --bin trading_system` completed successfully (1m04s); final workspace all-target check passed again. Canonical release binary is updated; existing running processes are not replaced or restarted.
- Full Infra test run encountered the unchanged 10ms duplicate-error aggregation timing test (`observability_protocol.rs:729`); isolated rerun passed. Do not report the full suite as green on that basis.
- Independent read-only review found no blocking issue; complete anyhow cause chains were retained per review.
- `cargo test --workspace -- --test-threads=2` was attempted, then stopped: `engine_generation_archive` spawned two `lsof -FnPca` safety enumerations that remained waiting for about five minutes (test PID 89006, lsof PIDs 89039/89040). Stop targeted only this verified test tree; the two lsof calls had returned by the time TERM was delivered, and five archive cases completed. Cargo ended with 143 before the full suite finished. A subsequent process check found no remaining test/lsof processes. The full workspace suite is **incomplete**, not passed. Core, Research and Runtime groups had completed before that point; no unrelated archive code was changed.

These are isolated regression results, not a new live-market shutdown measurement. A compression already in progress, queued accepted writes, or slow disk sync may still delay exit. Pending Wall archives are finalized at next startup, not by an unmanaged background process.
