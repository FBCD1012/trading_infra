# Crowd Entry Dynamic Probability Lifecycle Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated, event-driven Crowd Entry lifecycle that uses only Monte Carlo probabilities, performs one paired re-simulation for each material opposite event before formal release, and settles a frozen formal signal exactly 600 seconds after its own trigger.

**Architecture:** Put probability validation and lifecycle transitions in pure Rust modules, leaving Monte Carlo as the probability model and the lifecycle as engine state planning. The runtime creates unresolved candidates, invokes a common-random-number comparison only on a new opposite event, arms the existing Crowd Entry settlement kernel only after formal release, and writes a new versioned JSONL protocol under the isolated output directory while leaving all legacy score-bearing research files immutable.

**Tech Stack:** Rust, Tokio, serde/serde_json, deterministic Monte Carlo, existing Crowd Entry trade reservoir and SQLite settlement kernel, JSONL event journals, Cargo tests.

---

## Engineering Constraints

- Work only in `/private/tmp/trading-system-main-runtime` on branch
  `codex/crowd-entry-dynamic-probability`.
- Follow @superpowers:test-driven-development for every behavior change.
- Follow @trading-system-engineering for terminology, isolation, terminal output,
  and verification.
- Do not start, stop, rebuild, or signal any user-running service.
- Do not modify liquidity collection, Alpha, Edge, Paper, Live, Polymarket,
  Binance ten-minute pricing, startup scripts, or shared settlement semantics.
- Remove score calculation from the active Crowd Entry protocol. Do not normalize
  old scores into percentages.
- Keep old score-bearing data files immutable. New records use new filenames and
  schema versions.
- Keep Crowd Entry research-only: `allow_paper = false`, `allow_live = false`, no
  execution adapter.
- Do not add a fixed candidate wait duration. A candidate transitions only on
  data or market-structure events.
- A formal signal freezes its direction, price, `T0`, and `T0 + 600s` target.

### Task 1: Replace the score protocol with validated probabilities

**Files:**

- Create: `src/crowd_entry/probability.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/forecast.rs`
- Modify: `src/config/crowd_entry.rs`
- Delete: `src/crowd_entry/intensity.rs`
- Test: `src/crowd_entry/probability.rs`
- Test: `src/crowd_entry/forecast.rs`
- Test: `src/config/crowd_entry.rs`

**Step 1: Write failing probability-conservation tests**

Add tests for a probability triplet, probability-only direction selection, and
invalid sums:

```rust
#[test]
fn crowd_probabilities_are_conservative_and_sum_to_one() {
    let p = CrowdProbabilitiesV1::new(0.64, 0.24, 0.12).unwrap();
    assert_eq!(p.leading_direction(), Some(ForecastDirection::Long));
    assert!((p.sum() - 1.0).abs() < 1e-12);
}

#[test]
fn probabilities_are_not_created_from_points() {
    assert!(CrowdProbabilitiesV1::new(0.80, 0.45, 0.0).is_err());
}

#[test]
fn unresolved_probability_gap_has_no_direction() {
    let p = CrowdProbabilitiesV1::new(0.46, 0.44, 0.10).unwrap();
    assert_eq!(p.decide(0.55, 0.08), ProbabilityDisposition::Unresolved);
}
```

Add a config serialization test that accepts the new probability boundaries and
has no `registration_score` or `conflict_score_gap` field.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::probability::tests -- --nocapture
```

Expected: compilation fails because the probability module does not exist.

**Step 3: Implement the minimal probability types**

Create validated primitives without point contributions:

```rust
pub const CROWD_PROBABILITY_VERSION: &str = "crowd_entry_probability.v1";

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CrowdProbabilitiesV1 {
    pub p_long: f64,
    pub p_short: f64,
    pub p_inactive: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProbabilityDisposition {
    Long,
    Short,
    Unresolved,
}
```

- Validate finite values in `[0, 1]` and a sum of one within `1e-9`.
- Build `CrowdProbabilitiesV1` only from ready `MonteCarloEstimateV1` crowd
  counts, never from old score values.
- Replace `IntentScores`, `ScoreSnapshot`, and score history in `forecast.rs`
  with `CrowdProbabilitiesV1`, `ProbabilitySnapshot`, and probability history.
- Keep blockers as categorical data-quality reasons with no points.
- Replace config fields with:

```rust
pub candidate_min_crowd_probability: f64, // 0.55
pub formal_min_conservative_probability: f64, // 0.55
pub min_probability_gap: f64, // 0.08
pub min_reverse_migration: f64, // 0.08
pub min_batch_direction_agreement: f64, // 0.80
```

- Validate all config probabilities at startup.
- Remove the active `intensity` module and all score construction.

**Step 4: Run focused tests and verify GREEN**

```bash
cargo test --lib crowd_entry::probability::tests -- --nocapture
cargo test --lib crowd_entry::forecast::tests -- --nocapture
cargo test --lib config::crowd_entry::tests -- --nocapture
```

Expected: all focused tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/probability.rs src/crowd_entry/mod.rs src/crowd_entry/forecast.rs src/config/crowd_entry.rs src/crowd_entry/intensity.rs
git commit -m "refactor: replace Crowd Entry scores with probabilities"
```

### Task 2: Add explicit-seed Monte Carlo and batch stability

**Files:**

- Modify: `src/crowd_entry/monte_carlo.rs`
- Modify: `src/crowd_entry/path_monte_carlo.rs`
- Test: `src/crowd_entry/monte_carlo.rs`
- Test: `src/crowd_entry/path_monte_carlo.rs`

**Step 1: Write failing common-random-number tests**

```rust
#[test]
fn explicit_seed_ignores_contract_identity() {
    let left = simulate_order_flow_with_seed(&input("a"), simulation_config(), 42).unwrap();
    let right = simulate_order_flow_with_seed(&input("b"), simulation_config(), 42).unwrap();
    assert_eq!(left.p_up, right.p_up);
    assert_eq!(left.p_crowd_long, right.p_crowd_long);
}

#[test]
fn ready_estimate_reports_batch_direction_agreement() {
    let estimate = simulate_order_flow_with_seed(&bullish_input(), simulation_config(), 7).unwrap();
    assert!(estimate.p_up_batch_agreement.unwrap() >= 0.0);
    assert!(estimate.p_up_batch_agreement.unwrap() <= 1.0);
}
```

Add path tests proving mutually exclusive mechanism probabilities still sum to
one under an explicit seed.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::monte_carlo::tests -- --nocapture
```

Expected: explicit-seed API and stability field are missing.

**Step 3: Implement the explicit-seed API**

- Keep existing wrappers for compatibility.
- Add `simulate_order_flow_with_seed` and
  `simulate_order_flow_with_path_seed` that both delegate to one internal
  simulator.
- Pass a supplied seed into `DeterministicRng`; use `stable_seed(contract_id)`
  only when no override is supplied.
- Add batch direction agreement and conservative direction probabilities:

```rust
pub p_up_batch_agreement: Option<f64>;
pub p_down_batch_agreement: Option<f64>;
pub p_up_conservative: Option<f64>;
pub p_down_conservative: Option<f64>;
```

Use the lower interval bound for UP and `1 - p_up_ci_high` for DOWN. Agreement is
the fraction of non-empty batches whose terminal probability is on the selected
side of `0.5`.

**Step 4: Run focused tests and verify GREEN**

```bash
cargo test --lib crowd_entry::monte_carlo::tests -- --nocapture
cargo test --lib crowd_entry::path_monte_carlo::tests -- --nocapture
```

Expected: deterministic and conservation tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/monte_carlo.rs src/crowd_entry/path_monte_carlo.rs
git commit -m "feat: support paired Crowd Entry Monte Carlo paths"
```

### Task 3: Implement the pure event-driven lifecycle engine

**Files:**

- Create: `src/crowd_entry/signal_lifecycle.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `src/crowd_entry/signal_lifecycle.rs`

**Step 1: Write failing lifecycle tests**

Cover immediate release, unresolved observation, data hold, structural
cancellation, conflict review, and immutable formal freeze:

```rust
#[test]
fn decisive_candidate_releases_without_waiting() {
    let mut engine = SignalLifecycleEngine::default();
    let update = engine.observe(decisive_original_observation(1_000)).unwrap();
    let LifecycleUpdate::FormalReleased(signal) = update else { panic!() };
    assert_eq!(signal.signal_ts_ms, 1_000);
    assert_eq!(signal.target_ts_ms, 601_000);
}

#[test]
fn unresolved_candidate_may_cancel_without_a_signal() {
    let mut engine = SignalLifecycleEngine::default();
    engine.observe(unresolved_observation(1_000)).unwrap();
    assert!(matches!(
        engine.observe(structure_invalidated(2_000)).unwrap(),
        LifecycleUpdate::CandidateCancelled { .. }
    ));
    assert!(engine.formal_signal().is_none());
}

#[test]
fn later_conflict_cannot_mutate_a_formal_signal() {
    let mut engine = frozen_engine();
    let before = engine.formal_signal().cloned();
    assert!(matches!(engine.observe(opposite_observation(2_000)).unwrap(), LifecycleUpdate::PathEvent(_)));
    assert_eq!(engine.formal_signal(), before.as_ref());
}
```

Add a test that advances timestamps without market changes and asserts no state
transition, proving there is no fixed wait timer.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::signal_lifecycle::tests -- --nocapture
```

Expected: module does not exist.

**Step 3: Implement the state planner**

Define explicit states and updates:

```rust
pub enum LifecycleStateV1 {
    Idle,
    Candidate(CandidateStateV1),
    ConflictReview(ConflictReviewStateV1),
    DataHold(HeldCandidateStateV1),
    FormalFrozen(FormalSignalV1),
    Cancelled(CancelledCandidateV1),
    Settled(SettledSignalV1),
}

pub enum LifecycleUpdate {
    None,
    CandidateCreated(CandidateStateV1),
    CandidateUpdated(CandidateStateV1),
    ConflictReviewRequested(ConflictReviewRequestV1),
    DataHeld,
    DataRecovered,
    CandidateCancelled { candidate_id: String, reason: String },
    FormalReleased(FormalSignalV1),
    PathEvent(PathLifecycleEventV1),
    Settled(SettledSignalV1),
}
```

- Keep retail crowd direction separate from recommended UP/DOWN direction.
- Release only when conservative probability, probability gap, batch agreement,
  data readiness, and market transmission pass.
- Use checked `SignalHorizonV1::from_signal` only at formal release.
- Do not store a candidate target timestamp.
- Freeze `FormalSignalV1` by value and reject any mutating transition.

**Step 4: Run tests and verify GREEN**

Run the Step 2 command. Expected: all state-transition tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/signal_lifecycle.rs src/crowd_entry/mod.rs
git commit -m "feat: add Crowd Entry signal lifecycle engine"
```

### Task 4: Detect opposite episodes and run one paired review

**Files:**

- Create: `src/crowd_entry/conflict_review.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/signal_lifecycle.rs`
- Test: `src/crowd_entry/conflict_review.rs`
- Test: `src/crowd_entry/signal_lifecycle.rs`

**Step 1: Write failing edge-latch and migration tests**

```rust
#[test]
fn one_opposite_episode_requests_one_review() {
    let mut detector = OppositeEpisodeDetector::default();
    assert!(detector.observe(original(), opposite_edge()).is_some());
    assert!(detector.observe(original(), same_opposite_episode()).is_none());
}

#[test]
fn recovery_allows_a_new_opposite_episode() {
    let mut detector = detector_after_first_episode();
    detector.observe(original(), recovered_structure());
    let second = detector.observe(original(), new_opposite_edge()).unwrap();
    assert_ne!(second.reverse_event_id, "first-event");
}

#[test]
fn paired_review_uses_the_same_seed_and_reports_probability_migration() {
    let result = review_pair(before_input(), after_input(), context(), config(), 99).unwrap();
    assert_eq!(result.before.seed, result.after.seed);
    assert!((result.p_up_migration - (result.after.p_up.unwrap() - result.before.p_up.unwrap())).abs() < 1e-12);
}
```

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::conflict_review::tests -- --nocapture
```

Expected: module and APIs are missing.

**Step 3: Implement episode identity and paired review**

- Detect an edge from probability migration plus categorical raw evidence:
  flow reversal, CVD reversal/collapse, zone reclaim/loss, depth
  absorption/migration, OI-price support, or failed price transmission.
- Hash `candidate_id`, opposite direction, episode ordinal, and the first edge
  timestamp into `reverse_event_id`.
- Store `S_before` and `S_after` as versioned `MonteCarloInputV1` snapshots.
- Reset the latch only after original structure recovery.
- Run both 600-second potential horizons with one comparison seed.
- Validate migration, conservative selected probability, gap, batch agreement,
  and observed transmission.
- Return `AcceptOriginal`, `AcceptOpposite`, `Unresolved`, or `Cancel`.

**Step 4: Run focused tests and verify GREEN**

```bash
cargo test --lib crowd_entry::conflict_review::tests -- --nocapture
cargo test --lib crowd_entry::signal_lifecycle::tests -- --nocapture
```

Expected: one review per episode and all four outcomes pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/conflict_review.rs src/crowd_entry/signal_lifecycle.rs src/crowd_entry/mod.rs
git commit -m "feat: review opposite Crowd Entry events once"
```

### Task 5: Add isolated JSONL journals and atomic restart state

**Files:**

- Create: `src/crowd_entry/journal.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs`
- Test: `src/crowd_entry/journal.rs`
- Test: `src/crowd_entry/recorder.rs`

**Step 1: Write failing storage tests**

Test exact filenames, append idempotence, restart loading, atomic state
replacement, and refusal to write outside the output directory:

```rust
#[test]
fn probability_protocol_has_six_isolated_files() {
    let layout = CrowdEntryOutputLayout::resolve_for_test(temp.path()).unwrap();
    assert_eq!(layout.candidate_events_jsonl.file_name().unwrap(), "candidate_events.jsonl");
    assert_eq!(layout.settlements_jsonl.file_name().unwrap(), "settlements.jsonl");
    assert_eq!(layout.runtime_state_json.file_name().unwrap(), "runtime_state.json");
}

#[test]
fn repeated_event_id_is_written_once_across_restart() {
    let mut journal = EventJournal::open(path()).unwrap();
    assert!(journal.append(&event("same-id")).unwrap());
    drop(journal);
    let mut reopened = EventJournal::open(path()).unwrap();
    assert!(!reopened.append(&event("same-id")).unwrap());
}
```

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::journal::tests -- --nocapture
```

Expected: journal module is missing.

**Step 3: Implement versioned journals**

- Add serde records for candidate, probability path, formal signal, path event,
  and settlement journals.
- Include `schema_version`, model version, protocol version, all configured
  probability boundaries, and `empirically_calibrated: false`.
- Scan IDs on open and append each ID once.
- Write one JSON object plus newline and flush.
- Write `runtime_state.json.tmp`, sync, and atomically rename it to
  `runtime_state.json`.
- Reject symlinks and normalized paths that leave the configured output root.
- Add the six approved paths to `CrowdEntryOutputLayout` while leaving legacy
  CSV and SQLite paths unchanged and unmodified.

**Step 4: Run focused tests and verify GREEN**

```bash
cargo test --lib crowd_entry::journal::tests -- --nocapture
cargo test --lib crowd_entry::recorder::tests -- --nocapture
```

Expected: layout, idempotence, and restore tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/journal.rs src/crowd_entry/recorder.rs src/crowd_entry/mod.rs
git commit -m "feat: journal Crowd Entry probability lifecycle"
```

### Task 6: Integrate candidates and conflict review into the runtime

**Files:**

- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/monte_carlo_input.rs`
- Modify: `src/crowd_entry/trade_reservoir.rs`
- Test: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/monte_carlo_input.rs`
- Test: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing runtime-flow tests**

Add deterministic fixture tests proving:

1. input readiness creates no placeholder probability;
2. a decisive first estimate registers immediately;
3. an unresolved estimate creates a candidate but no settlement payload;
4. an opposite edge invokes exactly two simulations with the same seed and one
   review event;
5. a repeated snapshot in the same episode invokes no additional review;
6. data hold/recovery preserves candidate state and emits only transition edges;
7. stale OI is non-blocking and marks uncertainty degradation;
8. cancellation leaves the settlement queue empty.

Use simulation and journal call counters in the runtime test seam rather than
sleeping or launching a network service.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::runtime::tests -- --nocapture
cargo test --test crowd_entry_forecast_process -- --nocapture
```

Expected: current runtime registers immediately from score eligibility and has
no candidate lifecycle.

**Step 3: Reorder snapshot processing**

Implement this runtime sequence:

```text
ingest trades -> dispatch due settlements -> check required data
-> build structural zones -> build fresh full-600s candidate MC input
-> run base probability estimate -> lifecycle.observe
-> optionally run paired conflict review
-> on FormalReleased only: create/arm contract and settlement payload
-> after formal freeze: record path events only
```

- Generate the candidate horizon as `observed_at + 600s` only for simulation;
  do not arm settlement yet.
- Select crowd direction from `p_crowd_long/p_crowd_short`, not features or
  scores.
- Choose recommended UP/DOWN from conservative terminal probabilities and path
  mechanism probabilities.
- Use a valid aggregate-trade price for formal `entry_price`.
- Persist lifecycle state after every non-`None` update.
- Treat OI as optional. When absent, run the configured uncertainty ensemble and
  widen the interval; do not add an OI blocker.
- Keep warmup output edge-triggered and concrete.

**Step 4: Run focused tests and verify GREEN**

Run the Step 2 commands. Expected: runtime and process tests pass without timing
sleeps.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/monte_carlo_input.rs src/crowd_entry/trade_reservoir.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: drive Crowd Entry from probability events"
```

### Task 7: Upgrade contracts, advice, records, and settlement to probability-only

**Files:**

- Modify: `src/crowd_entry/contract.rs`
- Modify: `src/crowd_entry/advice.rs`
- Modify: `src/crowd_entry/contract_recorder.rs`
- Modify: `src/crowd_entry/path_recorder.rs`
- Modify: `src/crowd_entry/monte_carlo_recorder.rs`
- Modify: `src/crowd_entry/path_monte_carlo_recorder.rs`
- Modify: `src/crowd_entry/settlement.rs`
- Test: each modified module's inline test module

**Step 1: Write failing schema and freeze tests**

- Assert candidate and registered-contract fixtures contain probabilities and no
  score fields.
- Assert the active protocol headers/serialized JSON contain no `score` key.
- Assert formal release uses its own signal timestamp and first valid trade
  price.
- Assert target minus signal is exactly `600_000ms` after an opposite review.
- Assert later opposite observations cannot change the frozen payload.
- Assert restart and repeated dispatch write one settlement ID.

**Step 2: Run focused tests and verify RED**

```bash
cargo test --lib crowd_entry::contract::tests -- --nocapture
cargo test --lib crowd_entry::settlement::tests -- --nocapture
```

Expected: score fields remain and immediate registration semantics fail the new
tests.

**Step 3: Implement the new active protocol**

- Replace `IntentAssessment` in contract candidates with the validated
  probability assessment.
- Change path dedupe keys from `(zone, direction, long_score, short_score)` to
  `(zone, direction, probability_snapshot_id)`.
- Make `ContractBook` accept only a `FormalSignalV1`; it no longer decides
  eligibility.
- Rewrite advice to consume UP/DOWN, crowd, and path probabilities. Do not retain
  score-derived `confidence`.
- Version or stop opening old score-bearing recorders. New lifecycle records go
  only to the JSONL journals from Task 5.
- Add a probability-only settlement payload version carrying crowd, terminal,
  interval, stability, and path probabilities.
- Continue using first-post-boundary trade settlement and existing SQLite
  idempotence.
- Leave old files on disk untouched; do not append new records to them.

**Step 4: Run all Crowd Entry library tests and verify GREEN**

```bash
cargo test --lib crowd_entry -- --nocapture
```

Expected: all Crowd Entry tests pass and no active protocol depends on scores.

**Step 5: Commit**

```bash
git add src/crowd_entry/contract.rs src/crowd_entry/advice.rs src/crowd_entry/contract_recorder.rs src/crowd_entry/path_recorder.rs src/crowd_entry/monte_carlo_recorder.rs src/crowd_entry/path_monte_carlo_recorder.rs src/crowd_entry/settlement.rs
git commit -m "refactor: make Crowd Entry records probability-only"
```

### Task 8: Replace the terminal with transition-only probability output

**Files:**

- Modify: `src/crowd_entry/display.rs`
- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/display.rs`
- Test: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing snapshot tests**

Assert exact event blocks for data preparation, candidate, opposite review,
formal signal, path event, settlement, and first Ctrl-C. Add negative assertions:

```rust
assert!(!output.contains("score"));
assert!(!output.contains("分数"));
assert!(!output.contains("多80/空45"));
assert!(!output.contains("snapshot is not execution grade"));
assert!(output.contains("蒙特卡洛模型概率 · 尚未经验校准"));
```

Verify repeated incomplete snapshots produce one transition line, not one line
per snapshot.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::display::tests -- --nocapture
cargo test --test crowd_entry_forecast_process -- --nocapture
```

Expected: old score and registration output fails the new assertions.

**Step 3: Implement event-driven formatting**

- Format only lifecycle updates, not polling cycles.
- Show raw CVD, flow acceleration, depth, price response, and OI freshness as
  measurements.
- Show all directional judgments as percentages with intervals when available.
- Clearly separate retail direction from recommended event-contract direction.
- Show formal `T0`, exact target, and remaining fixed 600-second settlement.
- Keep one Ctrl-C exit path and one final exit line.

**Step 4: Run focused tests and verify GREEN**

Run the Step 2 commands. Expected: all terminal snapshots pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/display.rs src/crowd_entry/runtime.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: display Crowd Entry probability transitions"
```

### Task 9: Verify isolation, migration boundary, and complete build

**Files:**

- Modify: `docs/plans/2026-08-03-crowd-entry-dynamic-probability-lifecycle-design.md` only if implementation facts require a correction
- Test: `tests/crowd_entry_forecast_process.rs`

**Step 1: Add final isolation regression**

Run the command against a temporary output directory with a fixture liquidity
server and assert only approved Crowd Entry files are created. Assert no path
under Alpha, Edge, Paper, Live, Polymarket, or shared research directories is
opened for writing.

**Step 2: Prove no active score protocol remains**

```bash
rg -n "registration_score|conflict_score_gap|long_score|short_score|IntentScores|ScoreContribution|score_crowd_intent" src/crowd_entry src/config/crowd_entry.rs tests/crowd_entry_forecast_process.rs
```

Expected: no matches. Historical documentation and immutable data files are out
of scope for this source-code assertion.

**Step 3: Run formatting and focused verification**

```bash
cargo fmt --all -- --check
cargo test --lib crowd_entry -- --nocapture
cargo test --test crowd_entry_forecast_process -- --nocapture
cargo run --quiet -- crowd-entry-forecast --help
```

Expected: formatting and tests pass; CLI help identifies the isolated research
command.

**Step 4: Run the complete suite and release build**

```bash
cargo test --all-targets
cargo build --release
```

Expected: all targets pass and the release binary builds.

**Step 5: Audit scope**

```bash
git status --short
git diff --stat main...HEAD
git diff --name-only main...HEAD
```

Expected: only Crowd Entry modules, Crowd Entry config/process tests, and the two
approved plan documents changed. No running service was touched.

**Step 6: Commit final verification adjustments**

```bash
git add src/crowd_entry src/config/crowd_entry.rs tests/crowd_entry_forecast_process.rs docs/plans/2026-08-03-crowd-entry-dynamic-probability-lifecycle-design.md docs/plans/2026-08-03-crowd-entry-dynamic-probability-lifecycle.md
git commit -m "test: verify dynamic Crowd Entry probability lifecycle"
```
