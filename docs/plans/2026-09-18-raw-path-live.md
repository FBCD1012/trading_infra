# Standalone Latest RAW Path Live Inference

> Implementation follows the approved standalone path design. No commit, promotion, or process shutdown is included.

**Goal:** Load the September 17 RAW-trained frozen path artifact and show remaining up/down P50/P80/P95 at T0+120s and T0+180s, without starting the RAW sample recorder.

**Architecture:** Research owns a standalone inference engine and display CLI; Infra supplies the existing Liquidity HTTP facts, process lock, observability and storage. Reuse the pure Core prefix feature function and existing frozen path quantile projection. Do not require M2, M3, volatility anchors, a joint artifact, or depth features absent from training.

**Tech Stack:** Rust, clap, serde JSON/JSONL, existing tracing and PID locks; Bash 3.2 launcher with shared REST gateway and owned-process cleanup.

## Design and alternatives

- Recommended: independent path consumer of existing live trade facts, same causal second grid as joint OOS. Separate output directory and immutable model binding.
- Rejected: relabel the old Path Risk V2 launcher (wrong artifact contract).
- Rejected: launch joint inference and hide its direction outputs (introduces unrelated dependencies and delays the 120s path output).

## Task 1: Contract tests first

Create `crates/trading-research/tests/raw_path_live.rs`: test both phases, exact training feature parity, frozen head predictions, prospective window admission, stale/future/gapped/late/reconnected input rejection, no rewriting emitted predictions, restart/output model binding and display semantics. Run release focused tests and observe missing implementation failure before adding code.

## Task 2: Standalone inference and CLI

Create `raw_path_live.rs`, `raw_path_live_display.rs`, and `src/bin/raw_path_live.rs`; export modules in research lib. Freeze a live T0 only after process startup and artifact cutoff; wait 1s for each second and reject beyond the existing 2s deadline. Use last trade at/before each second with maximum age 3s and exact `(second-1000, second]` flow. Reject connection/run changes, ID gaps and revisions after frozen seconds. Never reconstruct missed phases on restart. Preserve already emitted forecasts on later failure.

Output `raw_path_live_prediction.v1` JSONL and atomic `latest.json`, with model/build/session/run/source identities, phase/reference/target clocks, feature vector, and up/down quantiles. These are diagnostic inference outputs, not a replacement RAW training dataset or trade signals. Validate artifact before network I/O; fail on persistence errors. Trace remains background JSONL; show terminal status only on change.

## Task 3: Operator launcher

Create `scripts/start_raw_path_model_live.sh` and lifecycle tests. Reuse existing gateway and healthy compatible Liquidity; never replace shared processes. Start only the minimum Liquidity source if absent, wait on trade transport/freshness, supervise it, stop/reap owned children on one Ctrl-C. Default latest artifact is `raw_path_rust_v1_20260917_02/model.json`; separate output `logs/raw_path_model_live_v1`. No automatic model training, RAW collector or joint launcher.

## Task 4: Verification and handoff

Run focused Rust tests, launcher lifecycle tests, architecture executable initialization tests, formatting and affected crate checks. Build only the new release binary; do not replace the runtime binary or start real collection. Record actual tests and any full-workspace verification limits. Document one-command startup, first output timing (next T0 +120s), and the difference between nominal P95 and validated coverage.
