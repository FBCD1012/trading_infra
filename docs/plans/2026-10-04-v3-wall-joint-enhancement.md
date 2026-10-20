# V3 Wall Joint Enhancement Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Reconstruct historical V3 wall evidence and train a separately frozen, probability-space tree enhancement of the existing M2/M3 + Path joint model, with exact original-model fallback when qualified V3 input is absent.

**Architecture:** Share pure candidate preparation in Core; replay only published checksum-verified Raw Tape through Infra readers in Research. Retain phase/source identities, missingness and truncation. Fit chronological, matched-cohort comparisons in Research, never modify the running frozen model or live ledgers. Settlement remains original window T0+600 seconds.

**Tech Stack:** Rust, existing OrderBook and Market Tape reader, serde, existing probability-space trees and purged calendar splits.

## Approved design and workspace

The user chose A on 2026-10-04: historical reconstruction plus a new wall enhancement candidate, rather than waiting only for new live V3 samples. No promotion, live restart, deletion, commit, merge or push is authorized. Old wall features must not be renamed V3. Confirmed cancellation/refill/execution features cannot be invented from two static snapshots.

Reuse the current `codex/wall-evidence-continuity` checkout. Its uncommitted V3 prerequisites are absent from attached older worktrees; preserve all other changes. Run focused baseline tests before edits and verify affected packages. No concurrent Cargo jobs or live process operations.

## Batch 1 — Reconstructible evidence (review checkpoint)

### Task 1 — One pure peer-statistics implementation

Files: `crates/trading-core/src/liquidity_candidates_v3.rs`, its integration tests, `crates/trading-runtime/src/liquidity_wall_v2/candidates.rs`.

1. Add tests for nearest-price peer selection, left-first equal-distance ties, self exclusion, even linear median and too few peers.
2. Run `cargo test -p trading-core --test liquidity_candidates_v3`; observe the missing API failure.
3. Extract the current peer selection/linear quantile without changing arithmetic order. Runtime calls the same helper used by replay; existing candidate/lifecycle rules remain unchanged.
4. Run Core tests and Runtime candidate golden tests. No new repeated full-book preparation on the hot path.

### Task 2 — Causal depth reconstruction

Files: new `crates/trading-research/src/wall_candidate_replay.rs` and tests; register in research `lib.rs`.

1. Write failing synthetic-frame tests: snapshot plus delta bridge; sequence gap; transport generation change; duplicate update; crossed book; received-after-cutoff and stale depth; absent initial snapshot; bounded snapshot recovery buffer; future snapshot cannot repair an already closed cut; final incomplete interval not emitted.
2. Reuse `OrderBook`, the Binance depth parser and Core V3 detector. Buffer deltas while waiting for a recorded REST snapshot; validate the entire bridge before exposing a book. Clear state across explicit gaps/generations, never carry an old book through a missing sequence.
3. Emit one phase at 120/180 seconds per fixed UTC-aligned ten-minute window. Only receipt timestamps at/before the phase cut can enter it. Keep last accepted identity, update ID, generation, snapshot identity, local receipt time and stored tape timestamp.
4. Distinguish stored Tape `durable_at` from actual sync completion: current metadata is stamped before writer commit. Historical reconstruction is not proof that the old live consumer had processed it. Report this limitation and keep `online_availability_verified=false`.
5. Test V3 counts/truncation and nearest-prefix features against an equivalent live-prepared fixture. Reject unavailable sides/invalid values; do not encode missing as no wall.

### Task 3 — Immutable archive audit/build command

Files: new `crates/trading-research/src/bin/replay_wall_candidates.rs`, replay module; new output below `artifacts/research/` only.

1. Test archive manifest ordering, cross-partition sequence gaps/overlap, immutable output, provenance and rejection reporting.
2. Inventory closed depth manifests once; read with `visit_archived_market_frames` (checks raw/gzip/frame checksums). Do not open active segments or mutate checkpoints. Persist source hashes and per-phase rows/rejections atomically.
3. Compile the research binary, run over the available closed depth archives, and report attempted/accepted/paired windows per UTC day, rejection reasons, source ranges, bytes and identity checks. Stop at this review checkpoint if exact historical inputs cannot be established; never silently substitute aggregated topology records.

## Batch 2 — Dataset and fitted candidate

### Task 4 — Original joint alignment and V3 feature contract

Files: new `crates/trading-research/src/joint_microstructure_rebuild/candidate_v3.rs`, new V3 dataset builder; minimal reuse/refactoring of `microstructure_joint_data.rs` where tested.

1. Test all available fixed windows are enumerated, not restricted to old strict-wall observations. Replay aggTrade independently, retaining receipt ordering, explicit gaps, last-at/before settlement and strike, and frozen base cutoff. Preserve first-after settlement only as a boundary-sensitivity audit; it is not the training label.
2. Reject future-trained bases and inputs unavailable by phase; enumerate unknowns, never invent quiet-stream health. Preserve exact M2/M3/Path original inference and label identity.
3. Project a versioned vector from original probability, M2/M3, Path, each side's V3 single/band facts and phase changes. Name retained-prefix aggregates explicitly and retain truncation/total counts; do not treat overlapping single/band facts as independent walls. Shared stateless online/offline feature function.
4. Keep all valid original-joint windows with exact fallback for missing V3, and report the paired V3 subset separately to expose coverage selection.

### Task 5 — Train and evaluate without forced improvement

Files: new V3 training command/module, reuse `model.rs`, `splits.rs`, `runner::metrics`.

1. Test missing V3 gives bit-exact original probability and feature/schema mismatches cannot invoke the expert.
2. Freeze the grid/protocol before evaluation: existing probability-space tree family, tune only on prior block, independent calibration selection, purged fixed-window chronological and daily folds.
3. Compare original, joint-only tree control, and joint+V3 on identical events. Include zero enhancement among calibration choices; leave original unchanged if the evidence does not support enhancement.
4. Report per-date and pooled Log Loss/AUC/binary Brier/ECE, coverage, independent windows, repaired/harmed errors and high-confidence errors. Insufficient dates/samples means insufficient evidence, not successful training.
5. Save immutable source-bound model/artifacts; repeated inspected historical comparisons are development validation, not fresh OOS.

### Task 6 — Candidate readiness, not automatic deployment

1. Verify focused tests, fmt, all-target check and affected/full workspace regressions, sequentially.
2. Request independent read-only code review; repair evidenced issues with tests.
3. Keep the live collector and legacy frozen model untouched. Propose separate paired OOS only after dataset/model checks; do not set observation-only flags to true cosmetically or reuse incompatible OOS directories.

## Evidence log

- Before this change: V8 had 4 predictions / 3 settlements / 0 wall interventions; archived depth inventory had 132 manifests spanning filenames from 2026-09-27 to 2026-10-04. Inventory counts are not verified samples or continuous coverage.
- Batch/task outcomes and exact commands will be appended after execution.

### Batch 1 implementation verification

- Task 1: extracted nearest-price peer selection and linear quantile into Core; Runtime delegates without changing the candidate policy. Core integration tests: 11 passed; Runtime candidate regressions: 9 passed.
- Task 2: added snapshot/delta reconstruction, bounded recovery buffer, exact phase cuts, generation/source/local sequence checks, stale/crossed/invalid rejection, provenance and truncation. Synthetic and serialized gzip/archive integration tests: 16 passed.
- Read-only review reproduced and repaired missing-local-sequence gaps across a phase cut (including an intervening control marker), valid control-only archives with equal endpoints, and a missing-data partition concealed by a trailing control-only endpoint. Each evidence defect had an observed red regression before repair. Final review reported no remaining blocking finding within Batch 1.
- Full affected library regressions: Core 70 passed; Research 318 passed; Runtime 822 passed, 7 ignored. The first sandboxed Runtime run had 5 temporary-listener permission failures; rerunning with permission for local test sockets passed. No production service was operated by those tests.
- `cargo check --workspace --all-targets --quiet` passed before the final endpoint check; final verification must be rerun after all Batch 1 edits. Full workspace tests remain a later integration checkpoint, not claimed here.
- First read-only archive run was stopped (owned research PID 54326 only) after review found missing-sequence handling issues. Its v1 output is marked ABORTED_BEFORE_PUBLICATION and is not a training source. Do not reuse it.
- Frozen wall model SHA remains `3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a`.
- Batch 2 dataset joining, fitted enhancement, and online inference adapter are not yet implemented. No trained V3 model or predictive improvement is claimed.

### Completed historical replay — Batch 1 review checkpoint

- `artifacts/research/v3_wall_depth_replay_20261004_v2/report.json` reports `COMPLETE_RECONSTRUCTION_ONLY`. The research command exited 0 after checking 132 closed depth partitions / 4,876,797 records. No source data was edited or deleted.
- Source manifest range: `segment-000056-20260927T113853.060Z-00000000000002165215` through `segment-000187-20261004T105131.862Z-00000000000007004404`. The inventory was fixed at replay start; ongoing retention/collection does not change this report.
- Attempted 2,018 phase cuts; accepted 1,415; rejected 603. Both 120s and 180s are present and valid in 703 fixed ten-minute windows. These are depth-evidence windows, not yet matched training examples and not an effective-independent-sample estimate.
- Rejections: exchange depth gap 245; generation ended 224; depth stale 75; generation started 35; generation changed 12; snapshot recovery buffer overflow 10; snapshot not bridged 2. Rejected cuts remain explicit in `phases.jsonl`.
- SHA-256 verification after completion matched the report: phases `89a419f57145048ffdfb308e0d8cf87198038462b0377f792a29e4e7be418d0e`; sources `c199c91e7217fc43fda8b8c9c89c9df534638a53fba7ba1334e56541d7ea4902`. The actual replay builder SHA was `3056b19bfde910f7e0093150645a7e5b16fb61e64ad0aee09ce6b4680a4115ac`.
- A subprocess regression caught progress logs classified as Runtime/unregistered rather than the registered Research module. Added the explicit module field and verified all 17 replay integration tests passed, including reading compressed shutdown logs. This diagnostic-only change followed the v2 replay; the immutable v2 builder identity and old logs were not rewritten.
- Core candidate integration rerun: 11 passed. Final workspace all-target check and formatting result recorded below after completion. Full workspace tests and Batch 2 remain pending.
- Proceed next with the original joint/aggTrade/settlement alignment; do not feed these new V3 fields into the legacy expert weights or replace missing lifecycle facts with zero.
- Final sequential verification after all code edits: `cargo check --workspace --all-targets --quiet`, `cargo fmt --all -- --check`, and `git diff --check` all exited 0. Batch 1 is ready for review; Batch 2 has not started.

### Batch 2 execution / contract clarification

- User authorized continuation after Batch 1. Existing checkout and frozen/live processes remain unchanged.
- Read-only review found the old offline `microstructure_joint_data` first-after settlement convention does not match current `fixed_joint_oos::settle_due` (last-at/before target, age <= 2 seconds, receipt by target+2 seconds). Corrected this plan's main label to preserve the requested existing joint/OOS contract; do not change live settlement. First-after is audit-only.
- Derived M0 minute closes must also retain the underlying trade timestamp and enforce close age <= 2 seconds, matching current live causal trade fallback. Ten timestamp keys alone are not proof of fresh minute closes.
- Preregistered candidate protocol before reading scores: original frozen joint + joint-only tree control + V3 tree enhancement; conditional binary probabilities from existing probability-space Brier trees; depths 1/2, rounds 0/20/40, leaves 20/40, learning rate .1, L2=10. Tune log loss on the prior tuning block; independent calibration selects original/expert mixing weight in {0,.25,.5,.75,1}, exact original fallback at 0 or when V3 is absent. Nonflat main comparator; flat labels retained and counted separately. Chronological 60/15/10/15 and prior-date daily folds, purge label-boundary overlap; do not use test labels to select the deployed candidate.
- First trade replay (`v3_joint_dataset_20261004_v1`) retained 482 original windows / 400 V3-paired, out of 1,009 attempted. It is retained unchanged for audit, not the selected training dataset. A last-ID-only duplicate check conservatively rejected nonadjacent replays; a regression demonstrated this before the repair. The repair uses a bounded 16,384-entry canonical T/price/quantity/maker/f/l identity cache, after local sequence/generation/receipt-clock checks. Exact duplicates never refresh price or freshness. Cache misses, conflicts and real transport gaps remain fail-closed. Raw gap-record count represents overlapping rejection intervals, not an independent network outage count.
- Feature projection also includes observed bid/ask depth extent (not a claim of full exchange depth), keeps single/band retained summaries separate, records truncation/counts, and never invents lifecycle/cancel/refill facts.
- Daily fold validation requires at least three dates AFTER selecting the qualified V3 training subset. Test labels cannot change trees or calibration; missing V3 remains bit-exact fallback. New serialized training regression verifies candidate reload and source/output hashes; first run failed on absent output hashes, then passed after adding the manifest to the final report.
- Current focused verification: 18 V3 dataset/training tests passed; 17 depth replay integration tests passed; 11 Core candidate tests passed. Independent read-only review reported no remaining blocker. Full workspace regressions and actual new training run remain pending below.

### Batch 2 actual reconstruction and fitted candidate

- Release command `v3_joint_research build` exited 0 and published `artifacts/research/v3_joint_dataset_20261004_v2/`. All 132 source partitions were checksum-verified. The source manifest SHA (`70e921517ea0d8e587e9528e8129209162efdf404f97344249558362a9db44b5`) and dataset SHA (`4871c0602b1199457b457f66990f5fe00dd7aea749042e6e681c458068388f33`) are identical to v1. Proven nonadjacent duplicates increased by 42,888; this corrected audit counts but did NOT recover additional qualified windows. Other integrity/freshness exclusions still apply. No rejected interval was silently healed.
- Retained 482 nonflat original-joint windows / 400 qualified V3, out of 1,009 attempted windows over UTC 2026-09-27 through 2026-10-04. Rejections: discontinuity 311, stale trade 101, stale M0 minute close 81, late second input 29, unavailable trade 4, insufficient closed-minute history 1. Of 82 valid-base fallback windows, 77 have rejected depth phases and 5 missing phases. Original and first-after audit labels disagree in 0 retained windows.
- `v3_joint_research train` exited 0 and published `artifacts/research/v3_joint_enhancement_20261004_v1/`. Builder/trainer binary SHA `4b2541bce73cb1b6bc590b51b8b73780c1689e5549232861b613f583c63eb434`. All seven final artifact hashes were independently checked with `shasum -c` and passed. Frozen original and existing live active-wall model hashes remain unchanged.
- Chronological matched V3 train/tune/calibration/test counts: 247/52/47/51 (three other eligible rows purged at boundaries); full test cohort 73 including 22 exact-fallback rows. Prior tuning chose depth 2 / 40 rounds / leaf 40 for the wall expert; independent calibration chose weight 0.5. This is a trained conditional probability-space enhancement, not adding new V3 features to old model weights.
- Full 73-window test: original Log Loss 0.634462 / AUC 0.795489 / binary Brier 0.221496; joint-only tree control 0.620719 / 0.750000 / 0.214847; V3 enhancement 0.623168 / 0.787218 / 0.216031. Wall corrected 8 original direction errors and introduced 6; its ECE is worse (0.128587 vs 0.122771). On the same 51 V3-qualified rows: original 0.631922 / 0.767081 / 0.220291; control 0.612251 / 0.718168 / 0.210773; wall 0.615756 / 0.773292 / 0.212468. No test-based winner selection.
- Prior-date validation has only two eligible test dates (UTC Oct 2/3), 122 unique windows / 101 V3-paired. Original 0.621212 / 0.744009 / 0.215846; control 0.619894 / 0.736383 / 0.215007; wall 0.622494 / 0.734205 / 0.216596. Wall corrected 4 and harmed 7. Fold weights were 0.25 and 0.0; zero was selected by the prior calibration block, not retroactively from test scores. Chronological and daily sets overlap and must NOT be added together. Two dates do not support a date-clustered confidence claim.
- Decision: retain immutable research candidates; improvement is NOT stable across dates and does not establish incremental wall alpha. No live promotion, CLI switch, collector operation or source/sample cleanup. All results are historical receipt-time reconstruction/development validation, not Future OOS; actual historical consumer availability remains unverified. Static candidate snapshots still do not prove lifecycle cancellation/refill/absorption.
- Final artifact review independently checked provenance and scoring. Daily folds refit different models (weights .25/0); they evaluate the training/selection procedure, NOT the saved chronological fixed candidate (.5). The two evaluation sets overlap in 42 windows and are not additive independent evidence. Chronological wall-minus-original Log Loss date-block interval [-0.016598, 0.066809] crosses zero, with only three test dates. Saved wall candidate SHA `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`; final report SHA `cfed0e345adba0ad93f5bc9322da1d2683dc38e8389a72b07ec9fee66ae106c1`.
- After model code/artifacts were finalized, `cargo check --workspace --all-targets --quiet`, `cargo fmt --all -- --check`, and `git diff --check` exited 0. Full workspace tests running sequentially after reconstruction/training (no overlapping Cargo/replay workload).
- First full workspace run passed Core/Infra/Research/Runtime libraries and new V3/replay integrations, then found two failures in the pre-existing Path Risk launcher test target. Its timestamp-only fixture helper used `create_dir_all`, permitting parallel tests to reuse fake scripts and cleanup ownership. A deterministic same-timestamp test failed (identical paths), then passed after replacing it with exclusive `create_dir` plus bounded collision retries. Only `tests/start_ten_minute_path_risk_v2_future_oos_script.rs` changed; production launcher logic did not. The complete seven-test launcher target then passed in 5.62s. Full fmt/check/workspace test rerun is the final gate below.
- Final sequential gate `cargo check --workspace --all-targets --quiet && cargo fmt --all -- --check && cargo test --workspace --quiet` exited **0** after the fixture repair. Includes Core 70 / Infra 203 / Research 318 / Runtime 822 passing library tests, all exercised integrations, V3 18, replay 17 and launcher 7. Existing ignored tests remain unexecuted; no live exchange/stress qualification is claimed. Temporary loopback/socket/mock-process permission was required for existing test fixtures; no production collector was operated. Independent read-only review accepted the test-only isolation repair. Batch 2 Tasks 4–6 are complete as research candidate delivery, not online deployment.
