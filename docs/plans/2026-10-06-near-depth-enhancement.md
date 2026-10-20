# Near observable-depth enhancement implementation plan

**Current approved contract:** the dynamic common-radius amendment at the end supersedes the fixed partial-20-bps draft below. Shared adaptive facts now require a backward-compatible Runtime/API addition; running processes and launcher defaults remain unchanged. The earlier partial-20 module is an unconnected draft, not a deployed or trained candidate.

**Goal:** Preserve the frozen M2/M3 + Path joint probability and train a separately identified enhancement using realistically observable near-book inputs, without requiring complete 200 bps.

**Architecture:** Reuse the existing aggregate-depth HTTP facts, retained receipt reconstruction, probability-tree expert and fitted conditional probability gate. A shared research projection accepts the observed 20 bps band plus coverage evidence; it never presents that band as complete. Existing full-range and observable-v1 artifacts/readers remain compatible. Runtime producers, collectors and launch defaults are untouched.

**Tech stack:** Rust, existing core depth contracts, research models and durable JSON artifacts.

## Approved design and boundaries

- User approved preserving the original joint, changing enhancement inputs and dynamic weights, comparing before deployment.
- Reuse this feature checkout: prerequisite depth/model work is dirty/untracked here. A clean worktree would omit it. Preserve unrelated files; no commit, merge, push, restart, deletion or live promotion in this task.
- Use only observed 20 bps bid/ask notional, imbalance, explicit side completeness, certified extent (capped at 20 bps), at T0/M2/M3, plus M3-minus-M2 log-depth and imbalance changes. No 100/200 bps requirement or feature. Extent and masks disclose measurement limitations, not estimated missing liquidity.
- Clock, freshness, source and continuity evidence gate admission, not directional gate training. Missing phases retain the original probability bit-for-bit. No same-wall absorption/refill/cancellation claim from aggregate changes.
- Dynamic gate uses base probability, expert disagreement, M3 imbalance and M2-to-M3 depth/imbalance changes. Learn weights in [0,1] on the separate later gate-fit period; no fixed 50/50 blend and no forced positive weight.
- Keep target T0+600s and phase times unchanged. Do not reinterpret this as ten minutes after entry.

## Predeclared experiment (before fitting new candidate)

One new candidate only; no holdout-driven search. Retain original context, tree depth 2 / 40 rounds / min leaf 30, gate depth 1 / min leaf 20 / L2 0.01. Compare base, retained observable-v1, and new near model on identical windows. Fit expert Sep28-Oct1 UTC, gate Oct2, score Oct3-4; purge boundary labels including settlement receipt grace. The cohort was already explored, so the score is retrospective exploratory evidence, NOT untouched OOS or release approval. Preserve 501 base rows including depth-unavailable rows, rather than comparing different populations. Minimum eligible stage counts stay 80/40/40.

## Task 1 — Shared near projection and receipt adapter

- Create `crates/trading-research/src/near_depth.rs`, `tests/near_depth.rs`; register in `src/lib.rs`.
- Write tests first: incomplete outer depth accepted with explicit mask; outer values ignored; local-history/replay parity; gap, stale, clock and source changes rejected; invalid intervening receipt cannot be skipped; different measurement ages cannot alter market features.
- Run `cargo test -p trading-research --test near_depth -j2` and observe missing implementation failure, then implement and rerun.
- Reuse `ReceivedRangeDepth` HTTP envelope and `ObservablePhase` replay envelope, reducing each to the same checked near-phase contract.

## Task 2 — Versioned model and dynamic gate

- Modify `src/observable_depth_training.rs` minimally: internal contract selection for existing v1 and new near model, shared fit/evaluation; preserve old serialization and inference.
- Add `tests/near_depth_training.rs`: frozen holdout-label invariance, wrong identity/schema rejection, exact fallback, market-dependent weights, old model cannot accept near inputs.
- Run new tests red/green, then old observable tests and retained artifact golden test.

## Task 3 — Reproducible comparison, not automatic deployment

- Create `src/near_depth_research.rs` and `src/bin/near_depth_research.rs` with unified observability.
- Verify source artifact hashes and unique window joins, reproduce base and old features/predictions, convert saved phases through shared near projection, preserve missing/rejected rows and causal cutoffs.
- Persist protocol before fit in a new output directory, then dataset, model, paired predictions/evaluation, source hashes and manifest. Never overwrite an existing directory or modify frozen source files.
- Train once on retained real data; recompute paired LogLoss/Brier/AUC independently from saved predictions. Report all/eligible metrics, per-date deltas, changes/corrections/harms, weight distribution and missingness.

## Verification and delivery

- Focused tests, preserved artifact golden, research library tests and `cargo check --workspace --all-targets -j2`; focused formatting and inspect final diff. Broader failures must be reported rather than hidden or repaired outside scope.
- Write the actual result and reproducible commands here after verification. No claim of improved model if measured results do not improve. A callable live adapter is not deployment; prospective OOS remains a separate explicitly authorized next step.

## User design question during implementation

The user approved dynamic common radius. Supersede the fixed-band input above: compute exact cumulative sums at a small predeclared radius ladder (0.1/0.25/0.5/1/2/3/5/8/10/13/20 bps) from raw price levels. Choose the largest radius certified complete on BOTH sides at ALL three phases. This is discrete adaptive radius, not interpolated/arbitrary-radius depth. Include selected radius and per-side counts. No amount of unverified outer observations expands certification. No positive/common usable band means exact base fallback.

Shared pure facts live in `trading-core/src/adaptive_depth.rs`. Add an optional, backward-compatible `adaptive_depth` field to the liquidity API and replay evidence, using the same core accumulation in Runtime and historical replay. Keep frozen `range_depth.v1` unchanged. Input gating remains strict on receipt, clocks, continuous source/snapshot lineage; only the required spatial radius changes for the separately trained model. Invalid receipt barriers cannot be skipped.

New task sequence: core projection tests; Runtime/replay publication tests; shared research phase projection and dynamic model tests; replay the retained original depth source list at existing base-window cuts; train once if stages suffice. The old 501 base rows/labels remain fixed, but unavailable/pruned source partitions must be reported, never filled from aggregate-band interpolation. Persist all reconstructed per-phase facts and hashes. Retain the unconnected partial-20 module/tests as an earlier draft; do not train or deploy it.

## Actual result — 2026-10-06

Implemented the dynamic-radius pure contract, optional Runtime/API facts, exact-price replay projection, separately versioned enhancement/gate trainer and a callable prospective receipt adapter. No launcher points at the new protocol, no collector was restarted, and no old model or sample was overwritten. The gate uses market features, not network age; missing input preserves the original joint probability exactly. Aggregate changes do not claim same-wall absorption, cancellation or replenishment attribution.

Independent code review identified and regression tests reproduced three continuity hazards. Fixed the intermediate clock-quality epoch, missing control-only archive barrier, and transient crossed/empty-book barrier. A subsequent good frame cannot conceal these breaks between T0/M2/M3. The review found no remaining P1/P2 within that scope.

Reconstruction output: `artifacts/research/adaptive_near_enhancement_20261006_v1/`. `protocol.json` was written before fitting; source hashes, executable SHA, feature contract, phase facts, original anchor files and all 501 unchanged base windows are retained. 125 of the original 133 depth partitions remain available; 8 missing partitions are explicit barriers. Read 4,575,844 frames, applied 4,441,246 deltas. No Binance requests.

### Population and stopping rule

| Stage (UTC) | Original rows | Eligible adaptive rows |
| --- | ---: | ---: |
| Expert fit (Sep28–Oct1; boundary labels purged) | 296 | 59 |
| Dynamic gate fit (Oct2; boundary labels purged) | 83 | 13 |
| Historical holdout (Oct3–4) | 121 | 68 |

One additional boundary row is purged. All 501 rows stay in the saved dataset. Exactly 140 pass the new depth contract. Minimum eligible counts remain 80/40/40; result is `INSUFFICIENT_DATA:[59,13,68]`. No expert/gate was fitted, no `model.json` was published, and no new LogLoss/AUC/Brier is claimed. The already-explored cohort is not fresh Future OOS. Do not resplit or borrow holdout rows after seeing this result.

Accepted radii: 0.5 bps × 7, 1 × 12, 2 × 7, 3 × 19, 5 × 29, 8 × 22, 10 × 25, 13 × 19. All 140 use less than 20 bps. No accepted window needs 200 bps.

Mutually exclusive first-rejection counts: no common certified radius 202; intermediate quality barrier 77; stale/future depth event 27; generation change 12; missing retained partition 43. Their sum plus 140 eligible equals 501. Additional defects can coexist behind the first rejection.

Independent JSON recomputation confirmed the stage counts, radius distribution and row totals. A separate Ruby calculation (without calling Rust projection) selected the maximum radius from snapshot bounds and recomputed log-notionals, imbalance, log-counts and M3-minus-M2 changes for all 140 accepted rows: maximum absolute feature difference 0. Of the 202 radius rejections, 200 have at least one midpoint outside the original snapshot's certified floor/ceiling. Example window `1790622600000`: T0 midpoint 83634.95, snapshot certified floor 83792.9, ceiling 84059.1. Smaller bps cannot prove completeness outside those bounds. The remaining two have no positive common band on the declared discrete ladder. Refreshing/expanding the certified source coverage is a separate acquisition change, not permission to fill historical unknown orders or silently call them absent.

### Reproduction and tests

```sh
cargo build --release -p trading-research --bin adaptive_near_research -j2
target/release/adaptive_near_research \
  --source artifacts/research/observable_depth_enhancement_20261005_v1 \
  --output artifacts/research/adaptive_near_enhancement_20261006_new_run
cargo test -p trading-research --test adaptive_near_artifact --test observable_depth_artifact -j2 -- --ignored
```

Choose a new output path; existing artifact directories are immutable. The artifact golden verifies exact original cohort/anchor retention, reprojects all saved phase facts, checks hashes and absence of a model when insufficient. Old observable-v1 golden predictions remain unchanged. Focused tests passed: 31 replay, 28 projection/training/compatibility, 8 core/contract, 4 Runtime replay/publication, and 2 local artifact goldens (73 total). Final workspace checks are recorded below after completion.

- `cargo check --workspace --all-targets -j2`: passed.
- New adaptive files: targeted `rustfmt --check` passed; `git diff --check` passed.
- `cargo fmt --all -- --check`: fails on pre-existing formatting in `fixed_joint_probability_oos.rs` and `joint_microstructure_rebuild/live_wall.rs`. Left unrelated work intact.
- Frozen full-range model SHA remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.
- `cargo test --workspace -j2`: Core library 70 passed, Infra library 204 passed/1 ignored, Research library 338 passed/3 ignored, Runtime library 828 passed/7 ignored; new adaptive/replay and Runtime publication integration suites passed. The run then stopped at the existing root architecture gate (166 passed, 2 failed: `every_executable_initializes_unified_observability`, `direct_console_writes_do_not_exceed_the_migration_baseline`). This is not a fully green workspace; tests scheduled after that failure did not run. Do not conflate these pre-existing repository checks with adaptive model training or live readiness.
