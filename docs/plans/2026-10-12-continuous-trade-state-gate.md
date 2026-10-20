# Continuous Trade State Gate Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Train and audit a small continuous-radius conditional weight model around the user's exact 0.5461 LogLoss / 0.1822 Brier candidate, without refitting or deploying that candidate.

**Architecture:** Preserve `available_trade_continuous_20261006_v1/model.json` (SHA256 `10603317ffa17e7c8d284230644c05ee59e5c86b8cc3316639b4e34ce17978f5`), its trade expert and original gate, and the matching frozen M2/M3/Path. Fit only a shallow conditional mixture gate on newly recorded, verified local-clock continuous-depth v2 windows. Missing depth returns the exact old candidate output; missing context returns the original base. This is a separate research candidate, not a change to the full-expert 80/40/40 requirements or release gates.

**Tech Stack:** Rust Research, existing DynamicGate, AvailableModel/ObservableModel, sealed phase evidence, canonical projections, probability scoring and immutable atomic JSON.

## Approval and scope

- User explicitly selected A on 2026-10-12: small state gate; chronological validation; models, row-level predictions/weights and report; no live switch.
- Keep current dirty feature branch because uncommitted source contracts are required dependencies. Attached older worktrees do not contain this contract. No Git integration, cleanup, downloads, collection restarts, source-data edits, or changes to launchers/live binaries.
- Build/test with one job. Use cached release dependencies for library tests and the **new offline binary only**; do not build or replace currently running release entrypoints. This avoids a full new debug dependency tree while preserving the live executable. Source data is read-only. Freeze an explicit observation cutoff before training.
- Target remains T0+600s using features through M3 (T0+180s); NOT entry+600s.

## Fixed experiment before fitting

- Training dates: Shanghai 2026-10-08 and 2026-10-09. Validation: Shanghai 2026-10-10 through 2026-10-12 03:30 exclusive (window starts). Explicit test boundary 2026-10-09T16:00:00Z; freeze window upper bound 2026-10-11T19:30:00Z. Purge labels plus 2 seconds crossing the boundary; only settled, sealed rows by the run's evidence snapshot.
- Both stages require at least 40 eligible, unique windows and both training classes. Existing expert is frozen and was selected before every new row, so no new expert-fit stage is needed.
- Gate depth 1, minimum leaf 20, lambda 0.01, no calibration or hyperparameter search. Gate inputs: original probability, frozen expert-minus-original, common certified radius, M3 imbalance, M3-minus-M2 log-bid, log-ask and imbalance. Use only v2 qualified depth; do not silently mix v1 receipt rules.
- Fit a same-split context-only gate using the first two fields as an ablation. Compare original, exact old candidate, context-only weight refresh, and radius-state gate on identical validation rows. Also report all valid trade windows with missing-depth fallback, separately from depth-eligible rows.
- The selected split/branch may ignore depth or worsen results. Report that faithfully. Do not force a depth split, retune, or select a live model from the test result.
- Historical 0.1822 is NOT the expected score of the new cohort. New data has been inspected operationally; label the result exploratory chronological validation, not pristine Future OOS or profitability proof.
- Same-wall process evidence remains out of this experiment; no institutional identity, iceberg or lifecycle-absorption claims.

## Tasks

### 1. Test-first pure gate and immutable frozen prior

Files: `crates/trading-research/src/continuous_trade_gate.rs`, `continuous_trade_gate/tests.rs`, minimal library export.

1. Write tests for unchanged prior fallback, identity/cutoff/protocol rejection, train-only fitting (test labels cannot alter either gate), boundary purge, feature order, and save/load equality.
2. Run `cargo test -p trading-research --lib continuous_trade_gate -j1` red; then implement using existing models/gate without changing their arithmetic or parameters.
3. Run the same tests green. Check old model bytes and inference remain identical.

### 2. Verified collector adapter and offline runner

Files: `continuous_trade_gate/collection.rs`, `continuous_trade_gate/research.rs`, `src/bin/continuous_trade_gate_research.rs`.

1. Test tampered seals, protocol drift, mismatched source/model IDs, duplicate windows, post-cutoff labels/features and immutable output collision before implementing readers.
2. Verify exact parent-model dependencies; reproduce contexts, frozen base outputs and 19 depth fields from saved three-phase evidence; validate label identities. Record reasons for unavailable/rejected rows and all source hashes. Do not acquire collector locks or call write-capable collector recovery.
3. Save copied dependencies, protocol, frozen dataset, model, predictions and report under a new immutable result directory, with report last. CLI uses unified observability.

### 3. Actual training and verification

1. Run focused and relevant library regressions, formatting and all-target checking proportionate to live load. Run actual offline Rust experiment once with the fixed choices above.
2. Independently recompute probabilities, learned weights, LogLoss/Brier/AUC, routing counts and artifact hashes from saved rows. Add review and regression fixes without retuning the model.
3. Deliver exact sample/split counts, old/new/ablation comparison, concrete learned conditions and one row-level decision example, artifacts and limitations. Explicitly state that the model is not live.

## Checklist

- [x] Source/model identification and user design approval.
- [x] Pure inference/fitting tests red then green.
- [x] Evidence seal test red then green; supplementary real-fixture semantic rejection and output-collision tests passed.
- [x] Actual training and independent audit.
- [x] Final verification and handoff; no live changes.

## Execution evidence

- Final artifact: `artifacts/research/continuous_trade_state_gate_20261012_v1/`.
- 353 scanned window directories; 147 usable trade rows, including 116 qualified depth rows. Train: 69 trade / 60 depth. Validate: 78 trade / 56 depth across 3 Shanghai dates. No existing row crossed the 2-second purge boundary. 199 windows lacked a frozen joint context and 7 lacked usable settlement; 31 valid trade rows had a depth barrier and retained prior-model fallback (22 of them in validation).
- Canonical original probability, 99-dimensional context, and 19-dimensional depth replay all had max error 0. Source files, old model, and live producer model remained unchanged.
- Learned depth gate: common radius <=10.336187032793749 bps => weight 0 (37 training rows); otherwise weight 0.7912781492033023 (23 training rows). This is a fitted state partition, not a universal microstructure safety threshold.
- Depth-eligible validation: prior LogLoss/Brier 0.6343864821/0.2221937408; state gate 0.6232190659/0.2173536137. However, only 1 directional error was corrected and 2 added. Across all 78 validation rows, the state gate still did not beat the unenhanced original joint. No retuning or promotion followed these results.
- First temporary smoke run and final publication produced byte-identical state and context-only models. Fixed dates/parameters were unchanged. Both are retrospective exploratory executions, not new Future OOS.
- Focused tests: 6 passed, 1 explicitly ignored real fixture. The real fixture was separately executed and passed, including six resealed semantic mutations on isolated temporary copies.
- Full Research library regression: 364 passed, 6 ignored. `cargo check --offline --release -p trading-research --all-targets -j1`, targeted release build, scoped rustfmt, and Node syntax check passed.
- Independent Node audit refitted both shallow gates from training rows, replayed the frozen expert and every validation prediction, verified fallback identity, source/artifact hashes, and LL/Brier/AUC. `independent_audit.json` records the result.
- Independent code review completed; requested negative tests and working-directory-safe source provenance were addressed.
- Live collector PID 67538 remained running with its original artifact. No restart, live model switch, order, sample rewrite, or deletion.
