# Crowd Entry Contract V2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace zone-owned Crowd Entry recommendations with one frozen recommendation and settlement per fixed ten-minute contract, using independent crowd-intent and market-response evidence and a single-card terminal display.

**Architecture:** Keep all work inside `src/crowd_entry/*`. Add versioned v2 intent/advice structures, a contract-owned state engine, v2 CSV/SQLite outputs, and a path recorder for non-primary zones. Runtime first evaluates a complete snapshot, then commits at most one contract registration; later observations never recalculate advice.

**Tech Stack:** Rust, serde, existing CSV helpers, existing SQLite settlement kernel, Tokio integration tests.

---

### Task 1: Independent Crowd Intent V2

**Files:**
- Modify: `src/crowd_entry/intensity.rs`

**Step 1: Write failing tests**

Add tests for `score_crowd_intent_v2`:

- buy acceleration + positive CVD scores long at 80 and registers without OI;
- sell acceleration + negative CVD scores short at 80;
- fresh aligned OI expansion raises the selected side to 100;
- changing price displacement, depth pressure, and withdrawal leaves v2 scores unchanged;
- both accelerations with neutral CVD do not register;
- reason codes contain only acceleration, CVD, and OI evidence.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::intensity::tests --lib`

Expected: compilation failure because v2 scoring/version does not exist.

**Step 3: Implement minimal v2 scoring**

Add `INTENSITY_V2_VERSION`, v2 weights 45/35/20, and `score_crowd_intent_v2`. Reuse registration blockers and disposition logic. Treat `inside_zone` only as a blocker/gate; do not award proximity points and do not read price/depth/withdrawal for direction.

Keep v1 function and constants unchanged for historical compatibility.

**Step 4: Verify GREEN**

Run: `cargo test crowd_entry::intensity::tests --lib`

Expected: all v1 and v2 intensity tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/intensity.rs
git commit -m "fix: separate crowd intent from market response"
```

### Task 2: Structural Advice V2

**Files:**
- Modify: `src/crowd_entry/advice.rs`

**Step 1: Write failing tests**

Add v2 tests proving:

- long v2 crowd + bullish response => `FOLLOW_UP`;
- long v2 crowd + bearish response => `FADE_DOWN`;
- short v2 crowd + bearish response => `FOLLOW_DOWN`;
- short v2 crowd + bullish response => `FADE_UP`;
- neutral response => Observe;
- score strength is `abs(long-short)/100` without subtracting zone points;
- missing OI/depth shrink toward 50%;
- v2 serialization version is distinct from v1.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::advice::tests --lib`

Expected: missing v2 estimator/types.

**Step 3: Implement advice v2**

Add `ADVICE_V2_VERSION` and a v2 estimator accepting v2 intent scores and the frozen feature snapshot. Reuse the stable action/direction enums and response thresholds, but calculate crowd strength from the raw v2 margin. Preserve v1 estimator unchanged.

**Step 4: Verify GREEN**

Run: `cargo test crowd_entry::advice::tests --lib`

Expected: all v1/v2 advice tests pass and all four actions are reachable.

**Step 5: Commit**

```bash
git add src/crowd_entry/advice.rs
git commit -m "fix: make crowd entry follow and fade independent"
```

### Task 3: Contract-Owned State Engine

**Files:**
- Create: `src/crowd_entry/contract.rs`
- Modify: `src/crowd_entry/mod.rs`

**Step 1: Write failing contract tests**

Define the desired API through tests:

- `ContractCandidateBatch` accepts every eligible zone from one snapshot;
- registration chooses the nearest primary zone deterministically;
- same-snapshot secondary zones remain resonance evidence;
- observing the same or later same-side zones never registers again;
- later opposite-side evidence returns one `PathConflict` update and then deduplicates;
- a new wall-clock window registers independently;
- contract ID/forecast ID are stable and contain no zone identity.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::contract::tests --lib`

Expected: module/API missing.

**Step 3: Implement the state engine**

Create contract-specific draft, registered state, candidate, update enum, and `ContractBook`. Own lifecycle by `window_start_ms`; freeze primary draft/advice data at first registration. Keep zone IDs only in primary/resonance/path evidence.

**Step 4: Verify GREEN**

Run: `cargo test crowd_entry::contract::tests --lib`

Expected: all lifecycle tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/contract.rs src/crowd_entry/mod.rs
git commit -m "feat: add crowd entry contract state engine"
```

### Task 4: V2 Forecast, Advice, And Path Persistence

**Files:**
- Create: `src/crowd_entry/contract_recorder.rs`
- Create: `src/crowd_entry/path_recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs`

**Step 1: Write failing recorder tests**

Assert:

- layout resolves `forecasts_v2.csv`, `advice_v2.csv`, `paths_v1.csv`, `settlements_v2.csv`, `advice_settlements_v2.csv`, and `settlement_control_v2.sqlite3`;
- no v1 filename is owned by the new layout;
- forecast/advice recorders write one row per contract and reload IDs after restart;
- path recorder retains primary/resonance/conflict role, zone identity, scores, and timestamps;
- duplicate material path identity is not appended twice;
- schema mismatch rotates rather than mixes rows.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::contract_recorder::tests --lib && cargo test crowd_entry::path_recorder::tests --lib && cargo test crowd_entry::recorder::tests --lib`

Expected: missing v2 recorders/layout.

**Step 3: Implement versioned persistence**

Create append-only v2 forecast/advice recorders and v1 path recorder using existing CSV policy. Change the runtime-owned output layout to v2 paths while retaining legacy recorder types for v1 tests and readers.

**Step 4: Verify GREEN**

Run the same focused commands; expect all to pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/contract_recorder.rs src/crowd_entry/path_recorder.rs src/crowd_entry/mod.rs src/crowd_entry/recorder.rs
git commit -m "feat: isolate crowd entry contract v2 data"
```

### Task 5: One Settlement Task Per Contract

**Files:**
- Modify: `src/crowd_entry/settlement.rs`

**Step 1: Write failing settlement tests**

Assert:

- task ID is contract-owned and excludes zone IDs;
- registering multiple resonance zones creates no additional task;
- v2 payload contains primary/resonance zones and frozen advice;
- timely result writes one row to each v2 settlement file;
- restart redelivery remains idempotent;
- late result remains invalid;
- v1 payload/result deserialization tests remain intact.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::settlement::tests --lib`

Expected: settlement only accepts zone-owned `RegisteredForecast`.

**Step 3: Implement v2 settlement payload/adapter**

Add v2 contract payload/result and adapter version, point runtime at the independent v2 SQLite database and v2 settlement CSVs, and embed frozen contract advice. Preserve legacy structs/tests but do not dispatch new v1 tasks.

**Step 4: Verify GREEN**

Run the focused settlement tests; expect all to pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/settlement.rs
git commit -m "feat: settle crowd entry once per contract"
```

### Task 6: Two-Phase Runtime Evaluation

**Files:**
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write failing runtime tests**

Extract/test a pure snapshot evaluation boundary proving:

- all zones are evaluated before contract mutation;
- three eligible zones produce one contract registration with three resonance zones;
- later eligible zones produce path updates only;
- later opposite intent does not change frozen advice or target;
- next window produces one new registration;
- estimator is invoked only for contract registration.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::runtime::tests --lib`

Expected: current for-loop registers per zone.

**Step 3: Wire v2 runtime**

Replace zone-by-zone mutation with collection then commit. Open v2 recorders/database, register one settlement task, persist all initial resonance zones as paths, and keep later same-side paths silent. Do not stop or signal existing processes.

**Step 4: Verify GREEN**

Run focused runtime tests; expect all to pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs
git commit -m "fix: register one crowd entry advice per contract"
```

### Task 7: Single Contract Card And Settlement Summary

**Files:**
- Modify: `src/crowd_entry/display.rs`
- Modify: `src/crowd_entry/runtime.rs`

**Step 1: Write failing display tests**

Snapshot/assert:

- registration prints one compact contract card with window, crowd side, recommendation, probability, primary zone, resonance count/sources, flow, response, frozen state, and target;
- internal `direction=`, `state=`, raw IDs, and repeated research prose are absent;
- same-side resonance emits nothing;
- first opposite path emits one compact conflict line;
- settlement prints direction/result/R/probability error in one line;
- Observe and late settlements use explicit labels.

**Step 2: Verify RED**

Run: `cargo test crowd_entry::display::tests --lib`

Expected: current zone card API/output differs.

**Step 3: Implement display-only formatters**

Add contract registration, conflict, and settlement formatters. Runtime passes already-decided structures; display performs no scoring. Consume acknowledged settlement results and print each settlement once.

**Step 4: Verify GREEN**

Run display/runtime tests; expect all pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/display.rs src/crowd_entry/runtime.rs
git commit -m "fix: show one crowd entry contract card"
```

### Task 8: Process Isolation And Full Verification

**Files:**
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing process assertions**

Require a fake snapshot with multiple eligible zones to produce:

- one registration card;
- one row each in `forecasts_v2.csv` and `advice_v2.csv`;
- multiple initial rows in `paths_v1.csv`;
- one durable settlement task;
- only v2 runtime-owned output names in a fresh directory;
- first SIGINT exit without touching sentinel/liquidity service.

**Step 2: Verify RED**

Run: `cargo test --test crowd_entry_forecast_process`

Expected: old multi-zone expectations/output names fail.

**Step 3: Update process integration behavior**

Make only the minimal fixture/assertion changes needed for v2 contract ownership.

**Step 4: Verify focused and full suite**

Run:

```bash
cargo fmt --check
cargo test --test crowd_entry_forecast_process
cargo test --quiet
cargo build --release
```

Expected: zero failures and successful optimized build.

**Step 5: Review isolation and integrate**

Verify the diff touches only Crowd Entry modules, its process test, and docs. Fetch latest `origin/main`, cherry-pick into the clean integration worktree, rerun full tests and release build, push main without force, and verify remote SHA.
