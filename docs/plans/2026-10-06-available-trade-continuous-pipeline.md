# Available Trade + Continuous Depth Pipeline Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Admit all usable historical trade rows to the current frozen-joint feature pipeline, using local exact continuous depth only when available; public aggregate depth remains archive-only.

**Architecture:** Preserve the frozen M2/M3+Path artifact and its 99-field enhancement context. Public historical RAW prefixes reconstruct that context using the same frozen inference; local continuous reconstruction contributes optional 19-field exact depth. Fit a trade-only expert/gate and independently attempt the existing trade+continuous expert/gate. A versioned bundle routes to the continuous branch only when fitted and evidence is present; otherwise to trade, and to the original only when enhancement input is absent. No aggregate depth is exposed to either feature vector.

**Tech Stack:** Rust Research, existing frozen inference, probability-space boosted trees, DynamicGate, immutable artifacts and SHA256.

## Approved scope and workspace

User explicitly chose trade + local continuous radius; aggregate depth archive-only. Reuse dirty `codex/wall-evidence-continuity` because required new protocols and artifacts are uncommitted dependencies. Preserve all existing files/changes. No commit, merge, push, restart, live promotion, data deletion or live network access.

## Protocol / fixed choices

- Fixed prediction at T0+180s, target T0+600s. Original identity b24aee0fbf98fcc48d72355222b23bfe939c235e71c7befeef358ab0d06fa2b7, selected through 2026-09-10 23:40 UTC. Earlier public rows remain audited, not current-base training rows.
- Canonical 99 fields are `observable_depth_training::context_names()`. Recompute public p2/p3/path/base from saved prefix features and frozen dependencies, never future excursion labels. Reproduce known saved fold-06 base/flow inputs as a check.
- Source tiers remain distinct: public event-time reconstruction versus closed local receipt-metadata reconstruction. No invented receipt times. Deduplicate by window start; prefer local by source policy fixed before looking at labels, record disagreements. Duplicate same-tier identities are errors. All paired evaluations compare base/enhanced on identical rows.
- Public aggregate bookDepth reference manifest retained separately, never passed to features/gates.
- Source inspection found public trade path/displacement/efficiency are intrasecond while local old replay uses second-end prices. The envelope preserves all 99 fields and source tier, but the cross-source trade expert selects only 63 semantically matching fields (18 original/Path context + 45 buy/sell/count/max/pressure fields). Its gate uses pressure only, not incompatible response fields. The local-only continuous expert retains its existing 99+19 contract. No new guessed response features or silent relabeling.
- Keep existing gate/test dates: 2026-10-02 / 2026-10-03 UTC; purge labels plus 2s at boundaries. Original base unchanged. Fit both branches with existing 80/40/40 minima, depth2/40 rounds/minleaf30; gate depth1/minleaf20/lambda .01. Insufficient depth disables only depth branch; trade training continues.
- Historical dates have been explored; results are retrospective chronological validation, not fresh Future OOS. No calibration or parameter tuning on holdout. Report source/date strata, counts, routing, weights, paired loss/AUC/Brier/ECE and errors.

## Task 1 — Canonical adapter and availability (test first)

Files: new `crates/trading-research/src/available_joint_data.rs`, `tests/available_joint.rs`, minimal `src/lib.rs` export.

1. Tests for exact 99-field ordering, no use of future excursion labels, public missing depth retained, local deterministic precedence, duplicate same-tier rejection.
2. Run `cargo test -p trading-research --test available_joint -j2` red.
3. Implement pure projection and source merge; reuse frozen Path/direction math, no bookDepth interpolation.
4. Run focused tests green.

## Task 2 — Branch-specific fitting and inference (test first)

Files: `observable_depth_training.rs` (new separately-versioned trade contract only), new `available_joint.rs`, tests.

1. Tests: trade model trains with no depth, wrong model identity rejected, absent trade falls back bit-exact original, unavailable depth falls back trade (not whole-row rejection), holdout-label changes cannot affect fitted artifacts.
2. Add trade contract using canonical context; preserve all old contracts. Trade gate sees base, expert difference and selected observed trade features.
3. Version bundle and routing. Insufficient branch data is explicit; no gate relaxation or silently swallowed unexpected error.
4. Run new and existing continuous/observable tests.

## Task 3 — Immutable actual data run

Files: new `available_joint_research.rs`, `bin/available_joint_research.rs`, output `artifacts/research/available_trade_continuous_20261006_v1`.

1. Verify raw manifests and saved source hashes; read all 92 days, audit cutoff exclusions, rebuild compatible rows with frozen base.
2. Verify local continuous artifact hashes and reproduce its 19 fields from saved phases. Merge by deterministic precedence; retain provenance and overlap ledger.
3. Save protocol, copied frozen dependencies, unified dataset, sources, aggregate archive-only references, branch training states, model, paired predictions and report. Fail if immutable output exists.
4. Run actual Rust release binary and independently audit base probabilities, feature shape, source counts, routing and metrics.

## Verification

Focused regression tests; release build and actual experiment; source/model hash checks; scoped formatting and workspace all-targets check. Broader workspace baseline has unrelated root architecture failures previously documented, never claim all-green. Independent review before completion; no live release.

## Actual experiment result (2026-10-06)

- Rust release runner completed into `artifacts/research/available_trade_continuous_20261006_v1` (new immutable directory, 6.9 MiB). Original/live model artifacts untouched.
- Scanned all 9,273 public rows; 7,329 precede the frozen base selection cutoff and remain excluded to avoid in-sample stacking evidence. Admitted 1,944 public rows, merged 501 local rows, preferred local on 158 overlapping window identities; zero label disagreements. Unified cohort: 2,287 windows.
- Trade expert / dynamic gate / holdout: 2,082 / 83 / 121 rows; one boundary row purged. Selected 63 matching fields, excluding incompatible intrasecond versus second-end response fields. Existing original inference reproduced on all 1,942 retained fold-06 comparison rows.
- Exact continuous depth: 142 eligible rows, stages 60 / 14 / 68. Branch status `INSUFFICIENT_DATA`; no continuous expert artifact fitted. Missing/insufficient depth does not remove trade rows. All 121 holdout rows route through the trade branch.
- All 122 aggregate-depth archives verified and referenced as archive-only. No aggregates enter feature/gate inputs.
- Paired holdout, 121 local reconstructed windows over two UTC dates: original Log Loss 0.5467944392, AUC 0.8437328955, Brier 0.1831187591, ECE 0.1193754177; enhanced 0.5461227748 / 0.8478379858 / 0.1822227511 / 0.1491437165. Seven direction errors corrected; three new errors. Date-level Log Loss improves on October 3 and worsens on October 4. This is not stable improvement or live OOS evidence.
- The fitted gate is not a fixed 50/50 blend: this small gate-fit cohort learned two leaves (weight 1 below original p=0.5064912603, otherwise 0). This is an observed fitted rule, not a market law or a manually imposed threshold.
- Bundle model SHA256: `10603317ffa17e7c8d284230644c05ee59e5c86b8cc3316639b4e34ce17978f5`; report SHA256: `092da4e3233f3ebb21721817787d691f2e2a04de317861b8ae071141576cec03`.
- Independent read-only review found no Critical/Important findings. Explicit local artifact tests reproduce continuous features, frozen legacy artifacts, new bundle inference and paired metrics; five passed. Workspace all-targets check passed. Final workspace regression results are recorded separately after completion.
- Final verification: `cargo test --workspace --no-fail-fast -j2` completed with 2,892 passed / 2 failed / 31 ignored. The only failures are the same two pre-existing root architecture gates documented in `2026-10-06-continuous-depth-radius.md:70` (old historical binary observability registration and 382 console calls versus 376 baseline). Full workspace formatting check still reports two pre-existing differences in `fixed_joint_probability_oos.rs` and `live_wall.rs`; scoped formatting and `git diff --check` pass. No unrelated fixes made. Full command/results receipt: `artifacts/research/available_trade_continuous_20261006_v1/verification.json`.
