# Crowd Entry Two-Axis Path Classification Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace lossy one-label crowd-path outcomes with mutually exclusive `settlement relation × path mechanism` results while preserving fixed ten-minute freezing, legacy payload compatibility, quiet display, and isolated storage.

**Architecture:** `path_monte_carlo.rs` owns the two orthogonal enums, joint classification, aggregation, marginal/conditional probabilities, and advice. Runtime continues to freeze one estimate per contract and settlement continues through the existing Crowd Entry settlement lane. Display and recorders consume the new schema without changing strategy lifecycle or shared liquidity infrastructure.

**Tech Stack:** Rust, serde, Tokio runtime, CSV append/rotation, SQLite settlement engine, Cargo tests.

---

### Task 1: Define two-axis path semantics with failing tests

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs`

**Step 1: Write the failing tests**

Add tests that require a `CrowdPathJointOutcome` containing a `SettlementRelation` and `PathMechanism`:

- an activated long path that touches the adverse zone, reclaims the entry zone, and settles above the window open is `FOLLOW × LIQUIDITY_SWEEP_RECLAIM`;
- the same path without reclaim is `FOLLOW × LIQUIDITY_SWEEP_NO_RECLAIM`;
- an opposite settlement with absorption evidence but no sweep is `OPPOSITE × ABSORPTION`;
- an opposite settlement without mechanism evidence is `OPPOSITE × DIRECT`;
- a flat settlement is `FLAT × NONE`;
- a path without entry touch or activation is `UNRESOLVED × NONE`.

**Step 2: Run the focused tests and verify RED**

Run:

```bash
cargo test --lib crowd_entry::path_monte_carlo::tests -- --nocapture
```

Expected: compilation/test failure because the two-axis types and classifier do not exist.

**Step 3: Implement the minimal classifier**

Add serde enums and `CrowdPathJointOutcome`. Classify the settlement relation independently from mechanism. Inside the mechanism axis, observed sweep/reclaim facts take precedence over inferred absorption; flat and unresolved use `NONE`.

**Step 4: Run the focused tests and verify GREEN**

Run the same focused command and require zero failures.

**Step 5: Commit**

```bash
git add src/crowd_entry/path_monte_carlo.rs
git commit -m "feat: classify crowd paths on two axes"
```

### Task 2: Aggregate joint and marginal probabilities

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs`
- Modify: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write the failing tests**

Require counts for every supported joint cell and assertions that:

- joint probabilities sum to one;
- settlement-relation marginals equal the sums of their joint cells;
- mechanism marginals equal the sums across settlement relations;
- activation-conditional follow/opposite probabilities sum to one after excluding flat/unresolved as documented;
- same seed and inputs remain deterministic.

**Step 2: Run the focused tests and verify RED**

```bash
cargo test --lib crowd_entry::path_monte_carlo::tests -- --nocapture
```

Expected: failure because the v2 estimate and joint counters are missing.

**Step 3: Implement the v2 estimate**

Add a versioned v2 estimate containing joint cells, relation marginals, mechanism marginals, and activation-conditional values. Keep legacy v1 fields deserializable with serde defaults; do not manufacture v2 probabilities for old records.

**Step 4: Run focused Monte Carlo tests and verify GREEN**

```bash
cargo test --lib crowd_entry::path_monte_carlo::tests -- --nocapture
cargo test --lib crowd_entry::monte_carlo::tests -- --nocapture
```

**Step 5: Commit**

```bash
git add src/crowd_entry/path_monte_carlo.rs src/crowd_entry/monte_carlo.rs
git commit -m "feat: aggregate joint crowd path probabilities"
```

### Task 3: Select direction first and mechanism second

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo.rs`

**Step 1: Write the failing tests**

Cover:

- follow direction above `0.57` with no mechanism above `0.57` returns generic `FOLLOW`;
- opposite direction above `0.57` with sweep dominant inside opposite paths returns `SWEEP_REVERSE`;
- opposite direction above `0.57` with mechanisms split returns generic `OPPOSITE`;
- activation below `0.50` returns `OBSERVE`;
- neither direction above `0.57` returns `OBSERVE`.

**Step 2: Verify RED**

Run the focused path tests and confirm the old advice ordering fails the new cases.

**Step 3: Implement minimal hierarchical advice**

Choose settlement direction from conditional direction probability first. Only after direction wins may a mechanism-specific label be selected using its probability conditional on that direction. Never let one mechanism override the terminal-direction decision.

**Step 4: Verify GREEN and commit**

```bash
cargo test --lib crowd_entry::path_monte_carlo::tests -- --nocapture
git add src/crowd_entry/path_monte_carlo.rs
git commit -m "fix: resolve crowd advice by direction then mechanism"
```

### Task 4: Persist the v2 joint schema safely

**Files:**
- Modify: `src/crowd_entry/path_monte_carlo_recorder.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/settlement.rs`

**Step 1: Write failing recorder and settlement tests**

Require:

- v2 probability CSV columns for relation and mechanism marginals/joint cells;
- incompatible v1 headers rotate before v2 append;
- one contract ID remains restart-idempotent;
- settlement output records observed relation, mechanism, sweep and reclaim facts;
- legacy settlement payload without v2 estimate still resolves without fabricated joint result.

**Step 2: Verify RED**

```bash
cargo test --lib crowd_entry::path_monte_carlo_recorder::tests -- --nocapture
cargo test --lib crowd_entry::settlement::tests -- --nocapture
```

**Step 3: Implement append/rotation and settlement mapping**

Use the existing output layout and settlement lane. Do not add a process or shared writer. Preserve append semantics and legacy serde defaults.

**Step 4: Verify GREEN and commit**

```bash
cargo test --lib crowd_entry::path_monte_carlo_recorder::tests -- --nocapture
cargo test --lib crowd_entry::settlement::tests -- --nocapture
git add src/crowd_entry/path_monte_carlo_recorder.rs src/crowd_entry/recorder.rs src/crowd_entry/settlement.rs
git commit -m "feat: persist two-axis crowd path results"
```

### Task 5: Update runtime and quiet display

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/display.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing display/process tests**

Require one frozen card to display relation marginals and concise mechanism breakdown, and one settlement card to display a label such as `顺势 × 扫后收回`. Preserve one-time path events, no repeated pause/recovery lines, and first-SIGINT exit.

**Step 2: Verify RED**

```bash
cargo test --lib crowd_entry::display::tests -- --nocapture
cargo test --test crowd_entry_forecast_process -- --nocapture
```

Expected: failures on new v2 labels/columns.

**Step 3: Implement runtime wiring and display**

Freeze the v2 estimate once, route it through the existing recorder and settlement payload, and render only the approved quiet card/event/card lifecycle.

**Step 4: Verify GREEN and commit**

```bash
cargo test --lib crowd_entry::display::tests -- --nocapture
cargo test --test crowd_entry_forecast_process -- --nocapture
git add src/crowd_entry/runtime.rs src/crowd_entry/display.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: show two-axis crowd path probabilities"
```

### Task 6: Final isolation and regression verification

**Files:**
- Verify only; modify only if a failing test identifies a defect.

**Step 1: Check formatting and diff scope**

```bash
cargo fmt --check
git diff --check a10e8f3..HEAD
git diff --name-only a10e8f3..HEAD
```

Confirm no Alpha, Paper, Live, liquidity ingestion, or startup script file changed.

**Step 2: Run complete verification**

```bash
cargo test
cargo test --test crowd_entry_forecast_process -- --nocapture
cargo build --release
```

Require zero failures and successful Release completion.

**Step 3: Commit any verification-only formatting fix**

Only if necessary, commit it separately. Leave the feature branch and worktree intact until the user chooses local merge, PR, keep, or discard.
