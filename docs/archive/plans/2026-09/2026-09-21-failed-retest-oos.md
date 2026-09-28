# Failed Retest Future OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a causal, research-only failed-retest episode and Future OOS sidecar to the existing Shock OOS chain without changing the frozen V3 trigger or ledger.

**Architecture:** Keep the pure episode state machine and persisted contracts in `trading-research`; reuse the existing `shock_candidate_oos` process's trade tape and Wall history so no new market connection is created. Publish all new records under an immutable V4 protocol and directory, with candidate entries settled ten minutes from their own observation time and metrics clustered by episode.

**Tech Stack:** Rust, serde/serde_json, existing trading-research JSONL persistence, existing Liquidity/Wall V2 contracts, cargo tests, shell launcher contract tests.

---

### Task 1: Define the failed-retest protocol and direction semantics

**Files:**
- Create: `crates/trading-research/src/failed_retest_oos.rs`
- Modify: `crates/trading-research/src/lib.rs`
- Test: `crates/trading-research/src/failed_retest_oos.rs`

**Step 1: Write the failing tests**

Add tests that assert:

- aggressive SELL maps to impacted BID and recovery UP;
- aggressive BUY maps to impacted ASK and recovery DOWN;
- every record uses `failed_retest_episode.v1`;
- an episode cannot skip directly from `INITIAL_SHOCK` to `FAILED_RETEST`;
- terminal states cannot transition again.

**Step 2: Run the focused test and verify failure**

Run: `cargo test -p trading-research failed_retest_oos --lib -- --nocapture`

Expected: FAIL because the module and protocol types do not exist.

**Step 3: Implement the minimal pure contracts**

Define typed enums for pressure side, recovery direction, evidence tier, episode state and terminal reason. Define immutable identities, state evidence, episode snapshot and a transition error carrying a machine-readable reason. Implement only direction projection and legal-transition validation.

**Step 4: Run the focused test and verify success**

Run: `cargo test -p trading-research failed_retest_oos --lib -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/failed_retest_oos.rs crates/trading-research/src/lib.rs
git commit -m "feat: define failed retest episode protocol"
```

### Task 2: Build causal state-transition evidence

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`
- Reuse: `crates/trading-research/src/shock_candidate_oos.rs`
- Reuse: `crates/trading-research/src/absorption_episode.rs`

**Step 1: Write the failing fixture tests**

Create deterministic trade/Wall fixtures for:

- an initial sell shock followed by absorption;
- reclaim followed by a material second sell attack that fails;
- the same path where the second attack establishes price acceptance below the first low;
- a one-tick spike beyond the low followed immediately by reclaim;
- a stale or sequence-broken Wall source;
- a fact timestamp later than the evaluation cutoff.

Assert the expected state and explicit rejection reason for each fixture.

**Step 2: Run the focused tests and verify failure**

Run: `cargo test -p trading-research failed_retest_oos::tests::transition --lib -- --nocapture`

Expected: FAIL because transition evidence evaluation is missing.

**Step 3: Implement raw evidence structures**

Persist separate numerators and denominators for both attack waves: aggressive quantity/quote, trade count, displacement, path length, extreme penetration, time and volume outside the extreme, add/cancel/execute/refill quantities, Wall distance/notional/movement and source quality. Keep unsupported ratios optional.

**Step 4: Implement causal transition evaluation**

Reuse the frozen Shock trigger only to seed an episode. Evaluate later states from facts whose exchange event time is not later than the current cutoff. Represent all tunable boundaries through a versioned `FailedRetestThresholdsV1` artifact; do not embed launcher constants.

**Step 5: Run the focused tests and verify success**

Run: `cargo test -p trading-research failed_retest_oos --lib -- --nocapture`

Expected: PASS, including rejection of future and stale facts.

**Step 6: Commit**

```bash
git add crates/trading-research/src/failed_retest_oos.rs
git commit -m "feat: evaluate causal failed retest transitions"
```

### Task 3: Record candidate-entry checkpoints without changing V3 decisions

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`

**Step 1: Write the failing compatibility tests**

For one episode, assert that the first arrival at absorption, reclaim, retesting and failed-retest emits exactly one checkpoint per state. Reprocessing the same facts must emit nothing. Add a golden assertion that enabling the tracker cannot change V3 `triggered`, `state`, entry price or settlement output.

**Step 2: Run the tests and verify failure**

Run: `cargo test -p trading-research failed_retest_oos::tests::checkpoint --lib -- --nocapture`

Expected: FAIL because checkpoint emission and compatibility projection are absent.

**Step 3: Implement checkpoint records**

Each checkpoint stores episode/state identity, observation time, reference price, state age, first/second attack facts, reclaim facts, dynamic Wall frame, evidence tier, quality reasons and source frontier. Use a deterministic checkpoint id derived from episode id plus state.

**Step 4: Prove the V3 trigger is unaffected**

Run:

`cargo test -p trading-research shock_candidate_oos::tests::v3_dynamic_wall_sidecar_cannot_change_frozen_trigger --lib -- --nocapture`

`cargo test -p trading-research failed_retest_oos --lib -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/failed_retest_oos.rs crates/trading-research/src/shock_candidate_oos.rs
git commit -m "feat: record failed retest entry checkpoints"
```

### Task 4: Add ten-minute checkpoint settlement

**Files:**
- Modify: `crates/trading-research/src/failed_retest_oos.rs`

**Step 1: Write failing settlement tests**

Assert that every checkpoint settles from its own `observed_at_ms + 600_000`, not from the parent M2/M3 window. Cover UP, DOWN, flat, insufficient future coverage, maximum favorable/adverse excursion and occurrence times.

**Step 2: Run the test and verify failure**

Run: `cargo test -p trading-research failed_retest_oos::tests::settlement --lib -- --nocapture`

Expected: FAIL because settlement is not implemented.

**Step 3: Implement settlement**

Use the continuous trade tape to choose the causal reference/final price under a documented tolerance. Persist terminal direction, displacement, MFE, MAE, their timestamps, coverage and rejection reason. Do not calculate event-contract expectancy without a real quote source.

**Step 4: Run the test and verify success**

Run: `cargo test -p trading-research failed_retest_oos::tests::settlement --lib -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/failed_retest_oos.rs
git commit -m "feat: settle failed retest checkpoints"
```

### Task 5: Integrate V4 persistence into the existing OOS process

**Files:**
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Test: `crates/trading-research/src/failed_retest_oos.rs`

**Step 1: Write the failing restart and discontinuity tests**

Use a temporary output directory to assert append-only episode/checkpoint/settlement files, deterministic resume deduplication, state termination on a source discontinuity, and a fresh identity after recovery.

**Step 2: Run the test and verify failure**

Run: `cargo test -p trading-research failed_retest_oos::tests::persistence --lib -- --nocapture`

Expected: FAIL because V4 persistence does not exist.

**Step 3: Add the bounded tracker to the current process**

Feed it the already merged trade tape and causal Wall history. Persist:

- `episodes.jsonl`
- `checkpoints.jsonl`
- `settlements.jsonl`
- `rejections.jsonl`
- `identity.json`
- `report.json`

Set the protocol to `shock_candidate_future_oos.v4`; keep all V3 files untouched and never open a second market connection.

**Step 4: Add nonblocking observability**

Emit state changes and rejection aggregates through the existing observability module. Do not emit per-trade logs or block the market loop.

**Step 5: Run focused tests**

Run: `cargo test -p trading-research failed_retest_oos shock_candidate_oos --lib -- --nocapture`

Expected: PASS.

**Step 6: Commit**

```bash
git add crates/trading-research/src/bin/shock_candidate_oos.rs crates/trading-research/src/shock_candidate_oos.rs crates/trading-research/src/failed_retest_oos.rs
git commit -m "feat: persist failed retest future oos"
```

### Task 6: Extend the compact CLI and report

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Write failing renderer tests**

Assert a stable compact line containing active episodes, failed retests, breakthroughs and pending checkpoint settlements. Verify that unchanged progress does not print another frame and that the market spinner remains tied only to new trade ids.

**Step 2: Run the test and verify failure**

Run: `cargo test -p trading-research shock_candidate_oos::tests::cli_progress --lib -- --nocapture`

Expected: FAIL until V4 fields are rendered.

**Step 3: Implement minimal presentation**

Keep the existing two progress bars. Add one V4 state line only; do not print individual episodes. Extend `report.json` with counts by state, evidence tier, direction, rejection reason and independent episode count.

**Step 4: Run the test and verify success**

Run: `cargo test -p trading-research shock_candidate_oos::tests::cli_progress --lib -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/shock_candidate_oos.rs crates/trading-research/src/bin/shock_candidate_oos.rs
git commit -m "feat: display failed retest oos progress"
```

### Task 7: Update the managed launcher contract

**Files:**
- Modify: `scripts/start_shock_candidate_oos_live.sh`
- Modify: `scripts/tests/test_shock_candidate_oos_live.sh`
- Modify: `docs/operations/shock-candidate-future-oos.md`

**Step 1: Write the failing launcher assertions**

Assert V4 protocol identity, `logs/shock_candidate_future_oos_v4`, frozen V3-trigger compatibility, managed upstream reuse, readiness wait, failure cleanup and one-Ctrl-C process-tree cleanup.

**Step 2: Run the launcher contract and verify failure**

Run: `bash scripts/tests/test_shock_candidate_oos_live.sh`

Expected: FAIL because the launcher still identifies V3.

**Step 3: Update the launcher and runbook**

Point only new runs to V4. Preserve V3 directories. Document the new state line, evidence tiers, restart behavior and `RESEARCH ONLY · NO TRADE` boundary.

**Step 4: Run the launcher contract and verify success**

Run: `bash scripts/tests/test_shock_candidate_oos_live.sh`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_shock_candidate_oos_live.sh scripts/tests/test_shock_candidate_oos_live.sh docs/operations/shock-candidate-future-oos.md
git commit -m "ops: launch failed retest oos v4"
```

### Task 8: Add episode-clustered evaluation

**Files:**
- Create: `crates/trading-research/src/bin/evaluate_failed_retest_oos.rs`
- Modify: `crates/trading-research/src/failed_retest_oos.rs`

**Step 1: Write failing grouped-evaluation tests**

Build fixtures where four checkpoints belong to one episode and assert they count as one independent cluster. Verify time split with a ten-minute embargo and separate reports for absorption, reclaim, retesting and failed-retest checkpoints.

**Step 2: Run the tests and verify failure**

Run: `cargo test -p trading-research failed_retest_oos::tests::evaluation --lib -- --nocapture`

Expected: FAIL because grouped evaluation is absent.

**Step 3: Implement descriptive and probability metrics**

Always report support, direction balance, MFE, MAE, remaining displacement and confirmation opportunity cost with clustered confidence intervals. Report Log Loss, Brier, AUC and ECE only when a frozen probability artifact is supplied; otherwise mark them unavailable.

**Step 4: Add matched comparisons**

Compare adjacent checkpoints within the same episode and matched baseline episodes within volatility/session/initial-shock strata. Never select thresholds on the scored Future OOS partition.

**Step 5: Run tests and build the evaluator**

Run:

`cargo test -p trading-research failed_retest_oos --lib -- --nocapture`

`cargo build --release -p trading-research --bin evaluate_failed_retest_oos`

Expected: PASS and successful release build.

**Step 6: Commit**

```bash
git add crates/trading-research/src/failed_retest_oos.rs crates/trading-research/src/bin/evaluate_failed_retest_oos.rs
git commit -m "feat: evaluate failed retest checkpoints"
```

### Task 9: Complete verification without starting formal collection

**Files:**
- Verify: all files above

**Step 1: Format and run focused tests**

Run:

`cargo fmt --all -- --check`

`cargo test -p trading-research failed_retest_oos shock_candidate_oos --lib -- --nocapture`

`bash scripts/tests/test_shock_candidate_oos_live.sh`

Expected: PASS.

**Step 2: Run affected architecture and workspace checks**

Run:

`cargo test --test architecture_boundaries -- --nocapture`

`cargo check --workspace --all-targets`

Expected: PASS. If unrelated pre-existing failures occur, record their exact command/output and do not claim full verification.

**Step 3: Build the operator binaries**

Run:

`cargo build --release -p trading-research --bin shock_candidate_oos --bin evaluate_failed_retest_oos`

Expected: successful release build.

**Step 4: Validate without mutating live state**

Run the launcher's validation-only mode and verify V4 identity, independent directory, unchanged execution authority and no duplicate market source.

Expected: validation succeeds and no collector remains running.

**Step 5: Commit verification-only documentation changes if needed**

Do not start, stop, reset, merge, push or promote any live process without explicit user authority.
