# Wall evidence continuity implementation plan

**Goal:** Preserve perpetual-market wall/near-book facts that are currently lost between candidate qualification, lifecycle tracking and OOS evidence, without changing settlement, frozen models or historical samples.

**Architecture:** Core gains additive optional evidence contracts; Runtime tracks physical book presence separately from wall qualification and exports bounded near-book summaries independently of the wall threshold. Research persists causal evidence and an explicit admission audit; untrained evidence never silently becomes frozen expert input.

**Tech Stack:** Rust, serde, existing Liquidity API, JSONL/CSV OOS ledgers and cargo tests.

## Scope and working tree

- User explicitly chose perpetual prices. Keep the fixed-window target and NO TRADE status unchanged.
- Work on `codex/wall-evidence-continuity` in the existing checkout: required earlier fixes are uncommitted here. Preserve all unrelated dirty/untracked files; do not transplant an older clean worktree over them.
- No live process operations, cleanup, merge, push or frozen-artifact mutation.

## Task 1 — Physical presence versus wall qualification (TDD)

Files: `crates/trading-core/src/liquidity_wall_v2.rs`, `crates/trading-runtime/src/liquidity_wall_v2/{engine,lifecycle}.rs`, research dynamic wall selector.

1. Add failing tests: an initially qualified wall drops below threshold but retains quantity; subsequent subthreshold removal/refill and distance updates remain observable; zero quantity really disappears; a subthreshold residual is not admitted as a qualified expert wall.
2. Run focused runtime tests and record expected failures.
3. Add optional book-presence metadata; keep qualification separate in the tracker. Track quantity/removals on every known range, not only qualified frames. Retain stale/gap/attribution gates. Legacy records without new fields remain readable.
4. Run runtime/core/research regressions. Physical presence alone must not become confirmed/active qualified-wall evidence.

## Task 2 — Bounded near-book evidence independent of wall filtering (TDD)

Files: core snapshot contract; runtime near-book helper, engine and module.

1. Add failing tests for a near-price large order hidden by remote liquidity, summed smaller levels and incomplete coverage.
2. Export cumulative 1/5/10/25/50 bps bands plus at most eight largest near levels per side, with source depth timestamp/update ID and coverage. These are descriptive scales, not admission thresholds.
3. Use one pass over each side, bounded output, no sorting/cloning the entire book. Attach additive optional evidence to the API; stale/gap evidence retains its own timestamp and never becomes fresh from polling.
4. Test legacy decoding, empty/invalid input, coverage and causal timestamps.

## Task 3 — OOS capture and admission audit (TDD)

Files: `crates/trading-research/src/joint_microstructure_rebuild/live_wall.rs`, focused research tests.

1. Test causal near-book capture at M2/M3 (never after cutoff), persisted evidence when no qualified wall exists, explicit absence for legacy sources, and rejection of physically present but unqualified walls.
2. Persist evidence separately from frozen feature projection; emit per-phase admission details and aggregate rejection counts. Keep old frozen 77-feature projection and fallback probability bit-exact.
3. Version evidence identity/default output if changed semantics could mix with older OOS. Never rewrite old data.

## Task 4 — Verification

Run focused tests, package tests, formatting, script tests if defaults change, workspace check/test. Record pre-existing failures separately. Build relevant release binaries if all scoped checks pass. Verify the frozen artifact SHA unchanged. No live restart is implied by a build.

## Acceptance and limits

- A drop below wall threshold no longer means raw displayed liquidity disappeared, and its subsequent changes remain recorded.
- Large near-price orders are retained as facts even if no wall qualifies.
- Every prediction explains which wall evidence entered the frozen expert and which evidence is observation-only.
- New near-book variables require a separately trained/versioned expert before they can influence probability. This repair does not claim predictive improvement or remove uncertainty about future liquidity.

## Implementation notes

- `book_presence` separates physical visibility from current wall qualification. Retained subthreshold quantities continue to update; inactivity retention is anchored to the last qualified observation, not refreshed forever by dust.
- `near_book_evidence.v1` records bounded 1/5/10/25/50 bps cumulative bands and up to eight largest levels on each side. `observed_extent_bps` is only an observed extent; `coverage_complete = null` until a certified snapshot boundary is propagated. A distant delta is not proof that the interval is complete.
- OOS captures causal M2/M3 near-book observations separately from the trained 77-feature projection. Each prediction stores `wall_input_audit`, phase diagnostics, and an explicit `near_book_used_by_expert = false`. No evidence observed after a phase cutoff is smuggled into that phase.
- LiveWall alone may ignore a nonqualified pending residual when a complete active wall remains on the same side and the residual contributes no interpretation counts. Shared shock/event consumers retain their existing strict gate. A sole residual is not converted into a trained null-side encoding.
- New multi-price residual decreases are marked `Unresolved` instead of being sent to the legacy single-price removal matcher. Quantity/presence facts remain; previously confirmed attribution is preserved. Requalification does not certify the ambiguous lifecycle. The existing qualified multi-price matcher is outside this repair and still needs a separately scoped per-price attribution change.
- Qualification/presence transitions are archived even when lifecycle state and interpretation do not change. Per-frame timestamps alone do not generate lifecycle events.
- The default output directory is `logs/active_wall_joint_future_oos_v7`; previous directories and user-specified overrides are untouched. Model artifacts and perpetual price/settlement semantics are unchanged. The model SHA-256 remains `3ae4df9019e39b91e469ff5b4122e4f8edd4357271114dcb8809e8f804a41e4a`.

## Review and verification record

- Red/green tests reproduced false disappearance of a 500-unit residual, omission of a near-price order below the whole-side threshold, incorrect inference of complete coverage, missing qualification-transition events, and a 3,000-unit outer-price execution misclassified as a residual cancellation.
- The expanded end-to-end sidecar test covers 20 cases including missing walls, future evidence, pending residuals, exact original-probability fallback, restart recovery and same-side active-wall admission.
- Independent read-only review found and checked the pending-residual isolation and coverage-uncertainty repairs, then accepted the multi-price residual safety protection. No live processes were operated by the reviewer.
- Script regression: 16 tests passed with localhost/test-process permissions; the narrow sandbox initially denied signal operations. A runtime-library rerun similarly passed after allowing its test-only listeners. These environmental failures were not treated as product failures or hidden by changing production logic.
- Final `cargo check --workspace --all-targets --quiet` passed.
- Final `cargo test --workspace --quiet` passed: **2,709 passed, 0 failed, 20 ignored**, across 205 test targets (including empty doctest targets). Runtime library: 821 passed / 7 ignored; Research library: 316 passed. The six generation-archive tests completed naturally in 360.56 seconds; no processes were terminated and no tests were newly skipped. An earlier invocation hit rustdoc dependency-linkage errors while build outputs were changing; the final isolated invocation passed including doctests.
- Final `cargo fmt --all -- --check` and `git diff --check` passed.
- Release build passed: `cargo build --release -p trading_system -p trading-research --bin trading_system --bin fixed_joint_probability_oos` (1m43s).
  - `trading_system` SHA-256: `3fb801bce3bbd675908e98fb8ced4af66620baa3d2220da6c14a51e6ca02b8bb`.
  - `fixed_joint_probability_oos` SHA-256: `81824927eae54097b8ce449d37d4b3faac3eefb0f568d61bbb8d970c3f642f59`.
  - Frozen model SHA rechecked unchanged after the build.
- No live restart, merge, push, sample cleanup or historical rewrite was performed. Changes remain on `codex/wall-evidence-continuity` in the existing dirty checkout; unrelated pre-existing changes were preserved. This task verifies the repaired code and fixtures, not a new live-market prediction or model performance improvement.
