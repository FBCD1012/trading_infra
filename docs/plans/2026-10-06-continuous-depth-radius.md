# Continuous certified depth radius implementation plan

**Goal:** Use the actual common certified radius of T0/M2/M3 bid/ask books, without the fixed 11-band ladder or a 20-bps ceiling, while preserving the original M2/M3+Path probability.

**Architecture:** Reuse the existing bridged book, coverage certificate, quality epoch, API envelope, replay and fitted enhancement trainer. Add optional exact-price evidence to the existing adaptive envelope; old band-based readers/artifacts remain valid. A separate continuous feature/model protocol computes the smallest of the six certified extents and re-accumulates each saved book at that same radius. No new source requests, collector restart, model promotion or sample deletion.

**Tech Stack:** Rust core facts, existing Runtime publication and Research replay/training, immutable JSON evidence.

## Approved scope and workspace

The user explicitly selected continuous, data-determined common radius over fixed-band selection. Work continues on `codex/wall-evidence-continuity`: prerequisite implementations are dirty/untracked in this checkout and a clean worktree would omit them. Preserve unrelated edits; no Git commit/merge/push. Existing baseline has two root architecture failures and two unrelated formatting differences, documented in the prior near-depth plan.

## Mathematical contract

For each phase with midpoint m, certified bid floor L and ask ceiling U, use r = max(0, min((m-L)/m, (U-m)/m) * 10000). Common radius is min(r_T0,r_M2,r_M3), using identical floating-point distance arithmetic for inclusion and certification. No fixed positive radius minimum, ladder, rounding to a band, or maximum bps. Prices remain tick-discrete; radius itself is not bucketed. If no positive common radius or either side has no observed levels within it, enhancement is unavailable, not zero pressure.

Preserve exact price/quantity pairs inside each phase's maximum common radius. A hard memory limit of 16384 levels per side is a transport/resource guard, not radius selection: exceeding it makes the entire exact-price payload unavailable; never truncate and call it complete. Validate schema, sorted/positive finite prices and quantities, side/mid relationship, certificate, clocks, identity, epoch and sequence. All prior quality barriers remain in force. Features remain radius, three phases of log bid/ask notional, imbalance, log bid/ask counts, and three M3-minus-M2 differences (19 total).

## Task 1 — Core exact evidence (test first)

- Add core `continuous_depth.rs` and tests. Embed optional exact evidence in `AdaptiveDepthV1`, populated by the same price-level scan used by live and replay construction.
- Test arbitrary 7.43-bps radius, >20-bps and <0.1-bps support, endpoint inclusion, exact sums/counts, midpoint motion, invalid books/certificates, no coverage and resource-budget failure. Verify old fields unchanged.
- Run focused core tests red then green. Add Runtime/replay publication assertions for the optional exact evidence, including invalidation.

## Task 2 — Research adapter and versioned trainer (test first)

- Extend `adaptive_near_depth.rs` with continuous projection/live receipt adapter, sharing temporal/lineage checks but never consulting the old bands.
- Extend `observable_depth_training.rs` through its internal contract selection, with a separate continuous model identity; same predeclared expert/gate parameters and exact base fallback.
- Test all three phases re-accumulate at the exact common radius, deleting/changing legacy bands does not affect continuous features, missing/intermediate bad receipts fail closed, holdout labels cannot alter fit, and old/new models reject wrong-family adapters.

**Review clarification:** Exact-price payload availability is required at the three feature cuts, not every intermediate HTTP poll. A non-cut `continuous=None` caused by the resource cap is not an order-book discontinuity; live and three-cut replay must agree whether or not that poll is observed. Intermediate outer-depth absence, bad clocks, source/certificate changes, sequence regression and quality epoch changes remain barriers. Old discrete adapter semantics are unchanged. Dedicated red/green regression covers both cases.

## Task 3 — Immutable reconstruction and comparison

- Add a `--continuous` mode to the existing research runner (keep legacy default), sharing source hash checks, base-window cohort, splits, raw archive replay, minimum stage counts and evidence outputs.
- New directory `artifacts/research/continuous_depth_enhancement_20261006_v1`; no reuse/overwrite of old artifacts. Record exact-price phase ledger, radius statistics, rejection counts, protocol and binary/source hashes.
- Fit only if predeclared 80/40/40 stage minima pass; otherwise report insufficient data, never resplit or relax quality to force training. This already-explored historical cohort is NOT new OOS.
- Independently recompute radius and all 19 features from saved real price levels. Preserve original base/cohort and verify old golden artifacts.

## Verification and handoff

Focused core/research/runtime tests, artifact reproduction, `cargo check --workspace --all-targets -j2`, formatting and diff check. Run broader tests as proportionate; report existing failures separately. Request independent code review of scope/numerical/causal contracts. No live deployment or release-ready claim.

## Actual implementation and evidence (2026-10-06)

- Continuous exact-price evidence is constructed in Core and reaches the existing Runtime API and Raw Tape replay. The continuous Research adapter ignores the legacy bands, computes the actual minimum across all six extents, and re-accumulates all three phases at that radius. All 19 features include the radius plus six log-transformed level counts, not just imbalance.
- Separate feature/model protocols: `joint_continuous_depth_features.v1` / `joint_continuous_depth_dynamic.v1`. The frozen original joint and old enhancement artifacts remain unchanged. No model was promoted and no live process was restarted.
- Test-first evidence: initial Core tests failed for the absent `continuous` field; Research tests failed for absent continuous adapters/trainer; dataset test failed for absent continuous preparation; review regression failed with `CONTINUOUS_EVIDENCE_MISSING`, then passed after distinguishing non-cut payload omission from actual book discontinuity. Independent static review closed the only P2 and found no remaining Critical/Important issue.

### Reconstruction

Command: `target/release/adaptive_near_research --continuous --source artifacts/research/observable_depth_enhancement_20261005_v1 --output artifacts/research/continuous_depth_enhancement_20261006_v1`.

Binary SHA-256: `055d92663689c0e2aed4056b3ec29c5425919ad2f96d5711684983f96de883c8`.

Reused the same 501 original windows and time split, 133 source partitions (125 retained, 8 missing), 4,575,844 frames and 4,441,246 applied deltas. All available source manifests/checksums verified by the existing replay infrastructure.

- 142 eligible windows (old ladder: 140); 142 distinct actual radii, from **0.01764287642331603** to **15.282473496201673 bps**. The two newly admitted radii are 0.01764287642331603 and 0.06502661657681097 bps. Synthetic tests separately cover 7.43 and 26 bps without rounding/capping.
- Rejections: 200 no positive common certified radius; 77 quality epoch barrier; 27 stale/future depth clocks; 12 generation changes; 43 windows affected by missing retained partitions. No missing depth was inferred or filled with zero.
- Preserved stage counts: **60 expert-fit / 14 gate-fit / 68 holdout**, below the predeclared **80 / 40 / 40** minima. Status `INSUFFICIENT_DATA`; **no new model.json, loss/AUC, live replacement or performance claim**. Previously explored cohort remains retrospective, not fresh OOS. The 142 count is availability, not an independent-sample or profitability claim.
- Immutable evidence: `artifacts/research/continuous_depth_enhancement_20261006_v1/{protocol,report,dataset,phase_ledger,sources}.json`. Phase ledger retains the exact price/quantity pairs used for independent reproduction (about 66 MiB).

### Verification so far

- Core adaptive/continuous: 7 passed. Research projection/training/dataset: 14 passed. Replay: 31 passed. Runtime publication/replay: 4 passed.
- All three local artifact goldens passed explicitly with `--ignored`: old observable model predictions, old discrete features, and new continuous features independently recomputed from actual prices. Original cohort/context/labels/base probabilities retained.
- Release build passed. Live-model SHA remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.
- `git diff --check` and explicit `rustfmt --check` on scoped files passed. Workspace formatting still reports only the two pre-existing unrelated diffs in `fixed_joint_probability_oos.rs` and `joint_microstructure_rebuild/live_wall.rs`.
- Final `cargo check --workspace --all-targets -j2` passed.
- `cargo test --workspace -j2` first stopped at 12 Infra loopback-server tests with sandbox `PermissionDenied` errors. The authorized unrestricted rerun passed all 204 Infra library tests, then Core/Infra/Research/Runtime targets before stopping at the same two pre-existing root architecture failures: `historical_dynamic_enhancement` lacks unified observability initialization; direct console macros total 382 exceeds the frozen 376 allowance. Architecture suite: 166 passed / 2 failed. This is **not an all-green workspace claim**; later root targets/doc-tests were not reached. No unrelated architecture or formatting debt was changed.
- Test logs: `/private/tmp/continuous-depth-workspace-20261006.log` and `/private/tmp/continuous-depth-workspace-20261006-unrestricted.log`.
