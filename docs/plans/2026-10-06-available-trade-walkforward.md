# Three-month available-trade walk-forward implementation plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Retrain the current compatible trade expert and learned gate on all seven saved causal joint folds, and evaluate the unchanged 4,674-window / 47-day historical test cohort.

**Architecture:** Reuse immutable July–September RAW, each fold's frozen M2/M3+Path, canonical 99-field reconstruction and the current 63-field trade projection. Fit independent fold-specific experts and gates; do not combine incompatible base identities into one model. Aggregate bookDepth is not read or admitted; local continuous-depth work remains separate and unchanged.

**Tech Stack:** Rust Research, existing MatchingBase/reconstruct_public/fit_trade, central probability metrics and existing paired day bootstrap, atomic JSON and SHA256.

## Approval and fixed contract

- User approved the three-month / seven-frozen-fold route on 2026-10-06. Live model, original models, archives and earlier reports stay untouched. No promotion, process control, Git integration or cleanup.
- Continue in dirty `codex/wall-evidence-continuity`: required prior protocols are uncommitted here; a clean worktree would omit them. Preserve unrelated edits. No commit is authorized.
- Keep all eight original fold boundaries. Enhancement expert uses `correction_fit` (7 days). Gate uses `correction_select` plus `correction_calibrate` (8 days); no separate calibration in the current protocol. Keep original test windows exactly; purge target plus 2s before stage boundaries. Do not select splits or parameters from test scores.
- Parameters unchanged: expert depth2 / 40 rounds / minleaf30; gate depth1 / minleaf20 / lambda0.01; minimum stage counts80/40/40. Missing local depth does not reject public trade rows.
- Validate source manifest/report hashes, raw/flow IDs and labels, fold identities, base cutoffs, source joins, canonical reconstruction versus all saved correction vectors, and global unique test IDs. Report reused rows across folds separately from unique test windows.
- Persist input contracts, copied frozen dependencies, source and binary/code hashes, per-fold datasets/models/predictions, per-day/fold metrics, learned gates and paired UTC-day loss interval. History was previously explored and filtered on full 601-second freshness: retrospective validation, not prospective OOS or profitability evidence.

## Task 1 — Test-first fold adapter

Create `crates/trading-research/tests/available_joint_history.rs`. Test 4+4 gate-stage reuse, exact old test cohort, future-base rejection, row/evidence identity mismatch, duplicate/out-of-order test rejection and test-label independence. Run red before adding `src/available_joint_history.rs` and its library export. Reuse existing validators and `fit_trade`; run green.

## Task 2 — Immutable offline runner

Add a source-verified raw loader and seven-fold runner to the same focused module, plus `src/bin/available_joint_history.rs` registered with unified observability. Reuse existing frozen inference and reconstruct every saved correction row. Fail closed on any mismatch. Publish report last; refuse existing output directories. Add hash-corruption/immutable-output regression coverage and an ignored real-artifact audit before the actual experiment.

## Task 3 — Actual training and verification

Build `cargo build --release -p trading-research --bin available_joint_history -j2` and run with:

```
target/release/available_joint_history --history artifacts/research/three_month_current_joint_20261002_v1 --raw artifacts/research/three_month_raw_trade_v1_20261002 --output artifacts/research/available_trade_walkforward_20261006_v1
```

Run targeted tests and explicit real-artifact audit; independently reproduce probabilities and pooled paired loss/AUC/Brier, check date/identity counts and hashes. Run workspace all-target check, scoped formatting/diff checks, proportionate broader regression and independent review. Existing unrelated full-workspace architecture/format failures remain disclosed, not silently repaired. Report actual results, including deterioration, without auto-selecting/promoting a fold.

## Actual experiment — 2026-10-06

- Completed the actual Rust release run into new immutable `artifacts/research/available_trade_walkforward_20261006_v1` (43 MiB). No downloads or duplicate raw archives were needed; no live model/process, Git integration, old artifact or data deletion changes.
- All 9,273 July–September source rows were hash-verified. Reconstructed 15,020 fold-row exposures against saved correction vectors (overlapping training dates across folds are not independent new observations). Test cohort preserved exactly: **4,674 unique windows, 47 UTC dates, seven folds**.
- Expert/gate/test counts by fold: `[681,665,644]`, `[581,726,857]`, `[584,999,725]`, `[872,852,607]`, `[739,720,668]`, `[618,768,772]`, `[647,894,401]`. Current 63-field trade projection and all predeclared parameters retained; aggregate and local depth do not enter this public-history comparison.
- Paired pooled original → enhanced: Log Loss **0.5986133338562736 → 0.5892118692004875**; AUC **0.7524048991270028 → 0.7559468261374673**; Brier **0.20424063568677137 → 0.20123329027049575**; ECE **0.04085131897058485 → 0.02532397270113986**.
- Direction corrections **117**, harms **110**; accuracy 3,245/4,674 → 3,252/4,674 (69.43% → 69.58%). This is chiefly a probability-quality gain, not a major direction-hit-rate gain. Four folds and 31/47 days improve loss; folds 2, 5 and 6 worsen slightly. Latest fold loss **0.5954676108 → 0.5963579336**. No fold is selected or promoted from these scores.
- The expert also consumes original/Path context. This experiment compares the whole enhancement pipeline against the frozen joint, not against a separately fitted context-only enhancement expert; it does not isolate the incremental or causal contribution of trade information alone.
- Paired UTC-day bootstrap loss delta **−0.0094014647**, descriptive 95% interval **[−0.0148412634, −0.0043562392]**, 2,000 replicates using the existing implementation. Previously explored history and inherited full-601-second population selection remain limitations; interval is not proof of live alpha/profitability.
- Learned test weights range0–1, mean0.3479166005, median0.3178031875; 87 weight-zero and24 weight-one predictions. Latest fold learns0.8953748791 when original probability≤0.2712226491, otherwise0.1431604185. These are fitted conditional weights, not confidence guarantees.
- Report SHA256 `42cb8089f1926034711f6e716ebf8ccf9af63d9e1091145834a8d90157667b12`. Existing live model SHA remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`; prior single-base available model SHA remains `10603317ffa17e7c8d284230644c05ee59e5c86b8cc3316639b4e34ce17978f5`.
- Verification: red test initially failed for absent history module; 22 focused tests then passed. Four explicit local artifact tests passed, including independent arithmetic for every new probability, pooled loss/Brier/AUC and old frozen golden parity. `cargo check --workspace --all-targets -j2` passed; scoped formatting and diff checks passed. Full formatting still reports only the same two pre-existing files (`fixed_joint_probability_oos.rs`, `live_wall.rs`). Independent read-only review found no Critical/Important issues; its minor aggregate completeness test suggestion was added. Final post-review regression results are recorded in `verification.json` in the new experiment directory.
- Final post-review artifact audit passed; Research library regression **338 passed / 3 ignored**. Root architecture **166 passed / 2 failed**, exactly the two documented pre-existing gates (old historical binary observability and console count382>376). This is not an all-green-workspace claim. No full workspace test rerun, merge, release or cleanup was performed.
