# Wall Candidate Admission V3 Implementation Plan

**Goal:** Remove whole-side 1% as a veto on new near-price liquidity candidates while preserving frozen-model compatibility and market-data quality gates.

**Architecture:** Introduce a pure, versioned Core candidate rule with independent absolute-notional and local-anomaly admissions, plus adjacent price-band evidence. Runtime derives it from the existing topology/peer statistics and attaches it to independently timestamped near-book evidence. The legacy lifecycle and frozen expert stay on their original compatibility channel; V3 facts cannot masquerade as their trained inputs.

**Tech Stack:** Rust, existing topology, serde evidence contracts, causal M2/M3 OOS capture, cargo and launcher regressions.

## Approval, scope and alternatives

- The user approved the preceding proposal: absolute size OR local prominence, neighboring-level aggregation, whole-side share as a continuous feature rather than a veto.
- Replacing 1% with a smaller constant leaves the same denominator problem. Feeding expanded lifecycle records straight into old weights changes feature semantics. Use a separate versioned admission channel first, preserving the existing expert compatibility path.
- Continue the existing `codex/wall-evidence-continuity` checkout: the immediately preceding fixes are still uncommitted dependencies. Other attached worktrees do not contain them. Preserve all unrelated dirty/untracked files. No automatic commit, merge, deployment, model mutation or sample cleanup.
- An asynchronous user choice asks whether to extend this work to retraining. Until answered, implement recognition/version isolation only; do not invent or promote a new fitted model.

## Task 1 — Pure candidate rule (red → green)

Create `crates/trading-core/src/liquidity_candidates_v3.rs` and `crates/trading-core/tests/liquidity_candidates_v3.rs`; register in `crates/trading-core/src/lib.rs`.

1. Write tests proving a large single price level remains admitted when distant side notional increases; local prominence can admit below the absolute floor; absolute admission does not require peer statistics.
2. Verify tests fail before implementing the rule.
3. Implement independently labelled single-level and adjacent-band observations. Use existing 100k absolute and 4x peer values as initial descriptive settings, not claimed optimal thresholds. Preserve whole-side share numerically. A band cannot bridge a large price gap or exceed its explicit 5 bps span; its sum is not a single trader/order or confirmed wall.
4. Test invalid inputs, bounded output with explicit total/truncation, nonoverlapping bands and unknown local statistics. Price-band and single-level counts are separate and not independent wall/sample counts.

## Task 2 — Runtime/API integration (red → green)

Modify Core near-book contract, Runtime `candidates.rs`, `near_book.rs`, and `engine.rs`.

1. Test that the previously missed near-price order appears in V3 evidence while the legacy wall result remains unchanged. Source timestamp and depth update identity must remain causal.
2. Reuse prepared peer statistics for old and new admission. Do not perform a second full topology reconstruction or change legacy lifecycle ordering, thresholds, quality rules, or learned input values.
3. Attach optional versioned V3 evidence to near-book output. Gap/reconnect clears it with near-book evidence. Missing legacy fields remain readable as unknown, not zero.

## Task 3 — OOS contract and compact display (red → green)

Modify research `live_wall.rs`, `live_wall_display.rs`, focused `fixed_joint_oos.rs` tests and launcher defaults only if evidence identity changes.

1. Test causal capture/persistence of V3 candidates when no legacy wall qualifies; old expert probability/route must remain bit-exact.
2. Explicitly persist candidate policy and `used_by_frozen_expert=false`; reject attempts to project a V3 candidate payload through the old wall feature adapter.
3. Display candidate counts as evidence, separately from actual wall-expert use, without adding periodic output spam. Version new output directory; never rewrite existing ledgers.

## Task 4 — Verification/review

Run focused red/green tests, package regressions, script tests for changed defaults, fmt/diff check, workspace all-target check and full tests. Request independent read-only review under the code-review skill. Build relevant release binaries after verification, without restarting live processes. Record exact outcomes and unchanged frozen-model SHA.

## Boundaries

V3 admission means a fact is worth observing, not that it predicts direction or has confirmed execution/cancellation/lifetime evidence. No late evidence is inserted into frozen predictions. A compatible new expert requires separately rebuilt causal inputs, retraining and OOS validation; no promise of improved trading outcomes is made.

## Implementation and review evidence

- New Core candidate rules admit a near-price single level by absolute size OR local prominence. Whole-side share remains a continuous fact. Separate nonoverlapping adjacent bands use a 5 bps span and empirical Q75 gap limit. Each side/lane retains at most 64 records, with actual total counts and explicit truncation flags.
- Runtime reuses prepared peer medians for both V3 evidence and the unchanged legacy lifecycle. The V3 evidence saves its thresholds, peer method, neighborhood size and minimum peer count. Near-book observations retain original depth timestamp/update ID; each OOS phase also retains the source run/config identity from its cached observation.
- `near_book.candidate_admission` and `candidate_input_audit` distinguish observation-only candidates from trained expert input. The compact card exposes this distinction. Frozen expert feature conversion rejects a V3 payload; unknown V3 policy is marked unsupported. The default evidence directory advances to `active_wall_joint_future_oos_v8` without modifying old directories.
- Observed red tests: missing large-order candidate under the original path; missing candidate OOS audit; V3 payload accepted as legacy absence; missing compact-card candidate facts; mismatched default output directory; non-finite derived quantity; tiny positive levels accepted with zero/inconsistent side total; absent peer provenance and missing per-phase source identity.
- Focused green verification: Core V3 **9 passed**; Runtime wall module **72 passed, 1 ignored**; research library **318 passed**. The paired sidecar regression now covers 23 scenarios, including candidate-only fallback, legacy expert plus V3 observation, unsupported policy, causal timestamp boundaries and later source changes that must not relabel frozen evidence.
- Independent read-only review found the provenance and zero-denominator issues above; both were repaired after reproducing failing tests. A second review found no additional blocking issue. No reviewer ran Cargo or changed live processes.
- The existing frozen model SHA-256 remains `3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a`.

## Final verification — 2026-10-04

- `cargo fmt --all -- --check`: exit 0.
- `git diff --check`: exit 0.
- `cargo check --workspace --all-targets --quiet`: exit 0.
- `python3 -m unittest scripts.tests.test_fixed_joint_probability_live`: **16 passed**, including operator startup, cooldown, owned-child cleanup and parallel Ctrl-C drain coverage. Test subprocess/network permissions were elevated only for verification; no production processes were operated.
- `cargo test --workspace --quiet`: exit 0; **2,721 passed, 0 failed, 20 ignored across 206 result groups**, including doc tests. The long engine-generation archive group completed all six tests in 420.58 seconds. It was not killed or treated as a wall-compute regression. No release build ran during this full-workspace test.
- `cargo build --release -p trading_system -p trading-research --bin trading_system --bin fixed_joint_probability_oos`: exit 0, completed in 1m41s after the full test finished.
- Release `trading_system` SHA-256: `73c996fe6b6c151d30131dfec5eb909d45a7391fe6408775aaa372b1b6c5542a`.
- Release `fixed_joint_probability_oos` SHA-256: `716d5aed94cc93f847fdf6d507bd80950af896bef9169a75b2326bd69b9c4988`.
- Frozen model SHA-256 checked again after release build: unchanged (`3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a`).

No training, model promotion, live restart, merge, commit, push, or sample deletion was performed. No new real-market latency or predictive improvement is claimed. Work remains in the existing dirty `codex/wall-evidence-continuity` checkout at base `9d577f9`; unrelated user changes are preserved. This completes candidate recognition and version isolation, not integration of V3 facts into the legacy trained expert.
