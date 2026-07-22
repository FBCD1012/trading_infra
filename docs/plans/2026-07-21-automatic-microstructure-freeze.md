# Automatic Microstructure Freeze Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Automatically freeze qualified microstructure discoveries into an immutable, post-freeze validation lane without registering Paper or Live strategies.

**Architecture:** Add configuration for freeze thresholds and the approved initial candidate, implement a research-only state machine that consumes finalized forward-window markouts, and invoke it after the existing discovery report. Persist a small atomic JSON state and gzip immutable report snapshots.

**Tech Stack:** Rust, serde/serde_json, chrono, clap, Bash, existing microstructure edge and event-contract helpers.

---

### Task 1: Freeze Configuration

**Files:**
- Modify: `src/config.rs`
- Modify: `config.yaml`
- Test: `src/config.rs`

**Step 1: Write the failing tests**

Add tests proving defaults are disabled-safe, YAML overrides load nomination/review thresholds, and `MS-CANDIDATE-001` parses with the approved coarse signature.

**Step 2: Verify RED**

Run: `cargo test config::tests::microstructure_freeze -- --nocapture`

Expected: FAIL because freeze configuration types and fields do not exist.

**Step 3: Implement minimal configuration**

Add `MicrostructureFreezeConfig`, threshold structs, and configured candidate definitions. Add configurable state/report paths and the initial candidate to `config.yaml`.

**Step 4: Verify GREEN**

Run: `cargo test config::tests::microstructure_freeze -- --nocapture`

Expected: PASS.

### Task 2: Immutable Candidate State Machine

**Files:**
- Create: `src/research/microstructure_freeze.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/microstructure_freeze.rs`

**Step 1: Write failing boundary tests**

Cover:

- configured candidate insertion with deterministic condition hash;
- pre-freeze windows excluded from validation;
- nomination window freezes an automatic candidate but is not validation;
- the next complete window contributes validation metrics;
- duplicate window processing is idempotent;
- an existing candidate ID cannot mutate to a different signature.

**Step 2: Verify RED**

Run: `cargo test --test microstructure_freeze -- --nocapture`

Expected: FAIL because the module and state API do not exist.

**Step 3: Implement minimal state types and updater**

Create serializable candidate signatures, window metrics, discovery aggregates, validation aggregates, candidate status, and state schema. Implement deterministic hashing, automatic nomination gates, freeze boundary enforcement, review gate evaluation, and atomic JSON persistence helpers.

**Step 4: Verify GREEN**

Run: `cargo test --test microstructure_freeze -- --nocapture`

Expected: PASS.

### Task 3: Build Window Metrics From Markouts

**Files:**
- Modify: `src/research/microstructure_edge.rs`
- Modify: `src/research/microstructure_freeze.rs`
- Modify: `tests/microstructure_freeze.rs`

**Step 1: Write failing aggregation tests**

Create settled V3 markouts spanning coarse candidates and diagnostic contexts. Assert aggregation ignores session/volatility/latency in the signature, preserves those dimensions only as diagnostics, uses 10-minute event clustering, and computes same-window baseline EV and edge.

**Step 2: Verify RED**

Run: `cargo test --test microstructure_freeze window_metrics -- --nocapture`

Expected: FAIL because coarse frozen-candidate metrics are unavailable.

**Step 3: Implement the reusable metric builder**

Expose the minimum eligible/clustered facts needed from `microstructure_edge`, or add a narrow research helper that reuses the existing quality, timing, clustering, payoff, and baseline semantics.

**Step 4: Verify GREEN**

Run: `cargo test --test microstructure_freeze -- --nocapture`

Expected: PASS.

### Task 4: CLI And Operational Integration

**Files:**
- Modify: `src/main.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`
- Create: `tests/microstructure_freeze_cli.rs`

**Step 1: Write failing CLI and script tests**

Assert a `microstructure-freeze-update` command accepts a finalized forward-window specification, writes state and report paths, and the watcher invokes it after discovery without modifying Alpha stage configuration.

**Step 2: Verify RED**

Run: `cargo test --test microstructure_freeze_cli --test start_services_script -- --nocapture`

Expected: FAIL because the command and script integration do not exist.

**Step 3: Implement CLI and watcher call**

Load configured candidates, build current-window metrics, atomically update state, write a JSON snapshot, gzip it in the watcher, and prune only frozen-validation snapshots under their own budget.

**Step 4: Verify GREEN**

Run: `cargo test --test microstructure_freeze_cli --test start_services_script -- --nocapture`

Expected: PASS.

### Task 5: Documentation And Verification

**Files:**
- Modify: `README.md`

**Step 1: Document behavior**

Explain Discovery versus Frozen Validation, the initial candidate, output files, automatic freeze gates, and the explicit prohibition on automatic Paper/Live promotion.

**Step 2: Run focused verification**

Run:

```bash
cargo test --test microstructure_freeze --test microstructure_freeze_cli --test microstructure_research --test start_services_script
```

Expected: PASS.

**Step 3: Run full verification**

Run:

```bash
cargo fmt --check
cargo test
```

Expected: all non-ignored tests PASS.

**Step 4: Dry-run one frozen update**

Use a temporary state/report path and a completed historical forward-window specification. Confirm the configured candidate exists, discovery and validation counts are separated, and rerunning the same window leaves totals unchanged.
