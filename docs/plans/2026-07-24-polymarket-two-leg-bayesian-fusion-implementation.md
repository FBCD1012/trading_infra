# Polymarket Two-Leg Bayesian Fusion Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a research-only pipeline that projects two sequential Polymarket five-minute BTC direction contracts into an as-of ten-minute probability, compares it with an independent Binance fair probability, and produces a correlation-aware dynamic Bayesian posterior and fixed-payoff expectancy.

**Architecture:** Contract pairing and as-of quote ownership stay in `app`; deterministic time and distance features stay in `features`; frozen Markov/DBN inference and fixed-payoff decisions stay in `alpha`; training, calibration, reporting, and future-only validation stay in `research`. The implementation writes dedicated v1 shadow files and does not change current ten-minute v2, legacy Alpha, Paper, or Live behavior.

**Tech Stack:** Rust 2024, serde JSON/YAML, existing CSV/storage helpers, existing Polymarket Gamma/WebSocket snapshots, deterministic in-project Markov/Dirichlet and Bayesian inference, Cargo unit and integration tests.

---

## Worktree Constraint

The current workspace contains uncommitted ten-minute pricing and candidate
pipeline code required by this plan. Do not create a clean worktree from
`HEAD`, revert unrelated files, or stage unrelated changes. Implement with
narrow patches against the current workspace and commit only task-owned files.

### Task 1: Freeze The Two-Leg Time Protocol

**Files:**
- Create: `src/features/poly_two_leg_time.rs`
- Modify: `src/features/mod.rs`
- Modify: `src/config/research.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`

**Step 1: Write the failing protocol tests**

Add tests for:

```rust
let protocol = TwoLegTimeProtocol::for_window_start(0);
assert_eq!(protocol.first_leg, TimeRangeMs::new(0, 300_000));
assert_eq!(protocol.second_leg, TimeRangeMs::new(300_000, 600_000));
assert_eq!(protocol.phase_at(0), SamplePhase::M0);
assert_eq!(protocol.phase_at(180_000), SamplePhase::M3);
assert_eq!(protocol.phase_at(300_000), SamplePhase::M5);
assert_eq!(protocol.phase_at(480_000), SamplePhase::M8);
assert!(!protocol.first_leg.contains(300_000));
assert!(protocol.second_leg.contains(300_000));
```

Add configuration assertions for:

```rust
assert!(config.poly_two_leg_research.enabled);
assert_eq!(config.poly_two_leg_research.quote_max_age_ms, 2_000);
assert_eq!(config.poly_two_leg_research.contract_clock_tolerance_ms, 1_000);
assert!(!config.poly_two_leg_research.allow_paper);
assert!(!config.poly_two_leg_research.allow_live);
```

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test poly_two_leg_time --lib
cargo test config::tests:: --lib
```

Expected: compile failure because the protocol and configuration do not exist.

**Step 3: Implement the minimal time protocol**

Define:

```rust
pub const FIVE_MINUTES_MS: i64 = 300_000;
pub const TEN_MINUTES_MS: i64 = 600_000;

pub struct TimeRangeMs {
    pub start_ms: i64,
    pub end_ms: i64,
}

pub enum SamplePhase {
    M0,
    M3,
    M5,
    M8,
}

pub struct TwoLegTimeProtocol {
    pub window_start_ms: i64,
    pub settlement_ms: i64,
    pub first_leg: TimeRangeMs,
    pub second_leg: TimeRangeMs,
}
```

Use left-closed/right-open interval membership. Add a serde-defaulted
`PolyTwoLegResearchConfig` with dedicated paths, thresholds, model paths, and
both action flags false.

**Step 4: Run the tests and verify GREEN**

Run:

```bash
cargo test poly_two_leg_time --lib
cargo test config::tests:: --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/features/poly_two_leg_time.rs src/features/mod.rs src/config/research.rs src/config/tests.rs config.yaml
git commit -m "feat: define Polymarket two-leg time protocol"
```

### Task 2: Assemble Exact Polymarket Contract Pairs

**Files:**
- Create: `src/app/polymarket_context/two_leg.rs`
- Modify: `src/app/polymarket_context.rs`
- Modify: `src/app/polymarket_context/tests.rs`
- Modify: `src/app/polymarket_probability/discovery.rs`
- Modify: `src/app/polymarket_probability/tests.rs`

**Step 1: Write failing pair-selection tests**

Cover:

- exact C1/C2 clocks;
- slug discovery plus Gamma metadata validation;
- C1 selected at M0/M3;
- C2 unavailable before M5;
- C2 selected at M5/M8;
- an old C1 quote is never carried into C2;
- quote timestamp equal to C1 end belongs only to C2;
- future, stale, wide-spread, wrong-horizon, and wrong-window quotes are
  rejected with distinct blockers.

Example:

```rust
let pair = assemble_pair(window_start, sample_at_m3, &quotes, limits);
assert!(pair.first_leg_quote.is_some());
assert!(pair.second_leg_quote.is_none());
assert_eq!(pair.second_leg_status, LegStatus::NotStarted);
```

**Step 2: Run and verify RED**

Run:

```bash
cargo test app::polymarket_context::tests::two_leg --lib
cargo test app::polymarket_probability::tests:: --lib
```

Expected: failure because no pair assembler exists.

**Step 3: Implement pair assembly**

Add versioned types:

```rust
pub enum LegStatus {
    Live,
    Settled,
    NotStarted,
    Missing,
    Stale,
    WideSpread,
    ClockMismatch,
}

pub struct AsOfDirectionalQuote {
    pub market_key: String,
    pub contract_start_ms: i64,
    pub contract_end_ms: i64,
    pub quote_event_ms: i64,
    pub received_ms: i64,
    pub up_probability: f64,
    pub down_probability: f64,
    pub spread: f64,
}

pub struct PolyTwoLegPairV1 {
    pub schema_version: String,
    pub protocol: TwoLegTimeProtocol,
    pub first_leg_quote: Option<AsOfDirectionalQuote>,
    pub second_leg_quote: Option<AsOfDirectionalQuote>,
    pub first_leg_status: LegStatus,
    pub second_leg_status: LegStatus,
    pub blockers: Vec<String>,
}
```

Keep discovery of current and next slugs. Continue subscribing only to active
contracts. Use Gamma clock metadata for final pair identity.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test app::polymarket_context::tests::two_leg --lib
cargo test app::polymarket_probability::tests:: --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/polymarket_context.rs src/app/polymarket_context/two_leg.rs src/app/polymarket_context/tests.rs src/app/polymarket_probability/discovery.rs src/app/polymarket_probability/tests.rs
git commit -m "feat: assemble exact Polymarket five minute pairs"
```

### Task 3: Record Parallel Two-Leg Samples And Settlements

**Files:**
- Create: `src/app/poly_two_leg_samples.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/runtime.rs`
- Modify: `src/app/scan.rs`
- Modify: `src/app/tests/helpers.rs`
- Create: `src/app/tests/poly_two_leg_samples.rs`

**Step 1: Write failing recorder tests**

Prove:

- M0/M3/M5/M8 produce at most one row per event phase;
- restart restores pending settlements without duplicating rows;
- M5 stores the observed Binance intermediate price;
- settlement uses the original ten-minute strike;
- lag over the configured limit produces `INVALID_LATE`;
- write failure enters recorder SLO state;
- old ten-minute v2 files are unchanged.

**Step 2: Run and verify RED**

Run:

```bash
cargo test app::tests::poly_two_leg_samples --lib
```

Expected: compile failure because the recorder does not exist.

**Step 3: Implement the shadow recorder**

Write dedicated files:

```text
logs/poly_two_leg_samples_v1.csv
logs/poly_two_leg_markouts_v1.csv
logs/poly_two_leg_pending_v1.json
```

The row must include:

```text
schema_version
run_id
sample_id
event_cluster_id
sample_phase
sample_time
window_start_time
target_settlement_time
strike_price
current_price
intermediate_price
C1 identity/clock/quote/age/spread
C2 identity/clock/quote/age/spread
raw readiness flags
blockers
feature/model/protocol versions
```

Use the existing async runtime recorder and atomic pending checkpoint
conventions. Do not place gzip or budget maintenance in the hot path.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test app::tests::poly_two_leg_samples --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app.rs src/app/poly_two_leg_samples.rs src/app/bootstrap.rs src/app/runtime.rs src/app/scan.rs src/app/tests/helpers.rs src/app/tests/poly_two_leg_samples.rs
git commit -m "feat: record Polymarket two-leg research samples"
```

### Task 4: Train And Freeze The Polymarket Markov Model

**Files:**
- Create: `src/alpha/poly_markov.rs`
- Modify: `src/alpha/mod.rs`
- Create: `src/research/poly_markov.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/poly_markov.rs`

**Step 1: Write failing Markov tests**

Cover:

- five distance states map deterministically from frozen z-boundaries;
- transition rows sum to one;
- unseen cells use Dirichlet-smoothed backoff;
- M0/M3 marginalize over the second-leg prior;
- M5/M8 use the observed intermediate state and C2 quote;
- changing C2 changes M5/M8 but cannot change an earlier persisted M0/M3
  result;
- direct `p1 * p2` does not reproduce the Markov projection;
- model inference rejects a model trained at or after the sample timestamp.

**Step 2: Run and verify RED**

Run:

```bash
cargo test poly_markov
```

Expected: compile failure because model and trainer types do not exist.

**Step 3: Implement the frozen model and forward projection**

Define:

```rust
pub enum DistanceState {
    FarBelow,
    Below,
    NearStrike,
    Above,
    FarAbove,
}

pub struct FrozenPolyMarkovModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub z_boundaries: [f64; 4],
    pub probability_boundaries: Vec<f64>,
    pub dirichlet_strength: f64,
    pub transition_tables: Vec<FrozenTransitionTable>,
    pub shadow_actionable: bool,
}

pub struct PolyPathProjectionV1 {
    pub up_probability: Option<f64>,
    pub ready: bool,
    pub independent_events: usize,
    pub effective_samples: f64,
    pub backoff_level: String,
    pub terminal_state_mass: [f64; 5],
    pub blockers: Vec<String>,
}
```

Train only from timely, complete, independent events. Count each event once per
phase. Freeze z/probability bins and protocol hash with the model.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test poly_markov
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/poly_markov.rs src/alpha/mod.rs src/research/poly_markov.rs src/research/mod.rs tests/poly_markov.rs
git commit -m "feat: add frozen Polymarket path Markov model"
```

### Task 5: Preserve An Independent Binance Probability Channel

**Files:**
- Modify: `src/features/ten_minute_model.rs`
- Modify: `src/alpha/ten_minute_fair_value.rs`
- Modify: `src/alpha/ten_minute_pricing.rs`
- Modify: `src/research/ten_minute_fair_value.rs`
- Modify: `src/research/ten_minute_candidates/features.rs`

**Step 1: Write failing independence tests**

Prove:

```rust
assert!(BINANCE_FEATURE_ALLOWLIST
    .iter()
    .all(|name| !name.contains("poly") && !name.contains("cross_market")));
```

Also prove:

- raw structural probability is logged but not marked Binance-ready;
- frozen fair probability must predate the sample;
- model and feature protocol hashes must match;
- drift-blocked models are unavailable to fusion.

**Step 2: Run and verify RED**

Run:

```bash
cargo test ten_minute_model --lib
cargo test ten_minute_fair_value --lib
```

Expected: tests fail until the independence contract is explicit.

**Step 3: Add the independent channel contract**

Expose:

```rust
pub struct BinanceTenMinuteProbabilityV1 {
    pub raw_up_probability: Option<f64>,
    pub fair_up_probability: Option<f64>,
    pub ready: bool,
    pub model_version: Option<String>,
    pub trained_through_ms: Option<i64>,
    pub blockers: Vec<String>,
}
```

Keep all Polymarket values outside its feature input and protocol hash.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test ten_minute_model --lib
cargo test ten_minute_fair_value --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/features/ten_minute_model.rs src/alpha/ten_minute_fair_value.rs src/alpha/ten_minute_pricing.rs src/research/ten_minute_fair_value.rs src/research/ten_minute_candidates/features.rs
git commit -m "refactor: preserve Binance-only ten minute probability"
```

### Task 6: Add Correlation-Aware Dynamic Bayesian Fusion

**Files:**
- Create: `src/alpha/cross_market_fusion.rs`
- Modify: `src/alpha/mod.rs`
- Create: `src/research/cross_market_fusion.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/cross_market_fusion.rs`

**Step 1: Write failing DBN tests**

Cover:

- posterior remains in `[0, 1]`;
- M0 -> M3 -> M5 -> M8 updates are deterministic;
- Poly likelihood is conditioned on Binance bucket and phase;
- correlated identical inputs do not double the log-odds as naive Bayes would;
- insufficient exact-cell samples use the documented backoff;
- future observations and future-trained models are rejected;
- repeated updates with the same observation ID are idempotent;
- a simple synthetic lead/lag sequence moves the posterior toward the source
  that historically predicts settlement.

**Step 2: Run and verify RED**

Run:

```bash
cargo test cross_market_fusion
```

Expected: compile failure because DBN model and inference do not exist.

**Step 3: Implement the frozen DBN artifact and forward filter**

Define:

```rust
pub struct FrozenCrossMarketFusionModelV1 {
    pub schema_version: String,
    pub model_version: String,
    pub protocol_hash: String,
    pub trained_through_ms: i64,
    pub probability_boundaries: Vec<f64>,
    pub conditional_likelihood_tables: Vec<FrozenLikelihoodTable>,
    pub dirichlet_strength: f64,
    pub validation: FrozenFusionValidation,
    pub shadow_actionable: bool,
}

pub struct FusedProbabilityV1 {
    pub poly_up_probability: Option<f64>,
    pub binance_up_probability: Option<f64>,
    pub fused_up_probability: Option<f64>,
    pub uncertainty: Option<f64>,
    pub ready: bool,
    pub independent_events: usize,
    pub effective_samples: f64,
    pub backoff_level: String,
    pub blockers: Vec<String>,
}
```

Implement the conditional Poly likelihood ratio given Binance bucket and
sample phase. Persist enough state to update across the four phases without
reapplying an observation.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test cross_market_fusion
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/cross_market_fusion.rs src/alpha/mod.rs src/research/cross_market_fusion.rs src/research/mod.rs tests/cross_market_fusion.rs
git commit -m "feat: add dynamic Bayesian cross market fusion"
```

### Task 7: Add Logistic/GAM Benchmark And Future-Only Validation

**Files:**
- Modify: `src/research/cross_market_fusion.rs`
- Create: `src/research/cross_market_fusion_validation.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/cross_market_fusion_validation.rs`

**Step 1: Write failing validation tests**

Prove:

- event groups never cross train/validation splits;
- training timestamps strictly precede validation timestamps;
- four phases from one event have total weight one;
- Brier, log loss, ECE, calibration slope/intercept, and bootstrap EV are
  computed;
- the DBN cannot become shadow-actionable unless it beats base-rate,
  Poly-only, Binance-only, and Logistic/GAM benchmarks;
- confidence intervals bootstrap independent ten-minute events.

**Step 2: Run and verify RED**

Run:

```bash
cargo test cross_market_fusion_validation
```

Expected: failure because the benchmark and validator do not exist.

**Step 3: Implement chronological model comparison**

Use the existing ten-minute GAM machinery with a strict feature allowlist:

```text
sample_phase
poly_up_probability
binance_up_probability
logit_probability_gap
gap_change_10s
gap_change_30s
quote_age
spread
volatility_bucket
previous_fused_probability
```

Do not include outcome-derived, future quote, or post-settlement fields.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test cross_market_fusion_validation
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/cross_market_fusion.rs src/research/cross_market_fusion_validation.rs src/research/mod.rs tests/cross_market_fusion_validation.rs
git commit -m "feat: validate fusion against simple probability benchmark"
```

### Task 8: Convert Probability Difference Into Research Guidance

**Files:**
- Modify: `src/alpha/cross_market_probability.rs`
- Modify: `tests/cross_market_probability.rs`
- Modify: `src/event_contract.rs`

**Step 1: Write failing decision tests**

Cover:

```text
ConsensusUp
ConsensusDown
PolyLeading
BinanceLeading
DivergenceReversal
ConflictNoEdge
Unavailable
```

Prove:

- `p_up > 1 / 1.8` is point-estimate positive EV for Up;
- `p_up < 1 - 1 / 1.8` is point-estimate positive EV for Down;
- the no-trade zone blocks both directions;
- a large gap without a ready posterior remains NoTrade;
- guidance requires the confidence interval to clear break-even;
- Live and Paper flags remain false.

**Step 2: Run and verify RED**

Run:

```bash
cargo test --test cross_market_probability
cargo test event_contract --lib
```

Expected: assertions fail until fused guidance semantics exist.

**Step 3: Implement the research decision contract**

Add:

```rust
pub enum ProbabilityRelationshipState {
    ConsensusUp,
    ConsensusDown,
    PolyLeading,
    BinanceLeading,
    DivergenceReversal,
    ConflictNoEdge,
    Unavailable,
}
```

Record point expectancy, confidence-bound expectancy, raw/logit gap, lead/lag
state, blockers, and the exact model versions used.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test --test cross_market_probability
cargo test event_contract --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/alpha/cross_market_probability.rs tests/cross_market_probability.rs src/event_contract.rs
git commit -m "feat: classify cross market probability divergence"
```

### Task 9: Integrate Parallel Runtime Output And Reports

**Files:**
- Modify: `src/app/poly_two_leg_samples.rs`
- Modify: `src/app/ten_minute_pricing.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `src/research/poly_two_leg_report.rs`
- Modify: `src/research/mod.rs`
- Modify: `scripts/watch_microstructure_edge.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing integration and CLI tests**

Test:

- runtime emits all three probability channels without modifying v2 rows;
- reports load active and compressed rotated sources;
- report output is compressed and budgeted;
- report failure cannot stop Binance collection or microstructure Discovery;
- CLI options accept path, chronological split, bootstrap iterations, and
  output JSON;
- watcher invokes the new report only after the two-hour settlement delay.

**Step 2: Run and verify RED**

Run:

```bash
cargo test main::tests:: --lib
cargo test --test start_services_script
cargo test poly_two_leg_report
```

Expected: failure because CLI/report integration is absent.

**Step 3: Implement the research surface**

Add commands:

```text
poly-two-leg-report
cross-market-fusion-update
```

Reports must include:

```text
source coverage and gaps
readiness rates by phase
Poly/BN/fused Brier, log loss, and ECE
lead/lag transition counts
gap recovery time
condition EV and baseline EV
edge_vs_baseline
two-hour positive Edge ratio
bootstrap confidence intervals
model/backoff usage
```

Keep all output Research-only and compress artifacts outside the market-data
hot path.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test main::tests:: --lib
cargo test --test start_services_script
cargo test poly_two_leg_report
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/app/poly_two_leg_samples.rs src/app/ten_minute_pricing.rs src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/research/poly_two_leg_report.rs src/research/mod.rs scripts/watch_microstructure_edge.sh tests/start_services_script.rs
git commit -m "feat: report two-leg probability fusion research"
```

### Task 10: Enforce Calibration, Freeze, And Promotion Gates

**Files:**
- Modify: `src/config/research.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`
- Create: `src/research/cross_market_fusion_state.rs`
- Modify: `src/research/cross_market_fusion.rs`
- Create: `tests/cross_market_fusion_state.rs`

**Step 1: Write failing governance tests**

Prove:

- calibration blocks below 300 independent events, 72 hours, or 50 events per
  UTC session;
- incomplete two-hour windows are rejected even when first/last timestamps
  exist;
- future-only review blocks below 500 events or 30 windows;
- review blocks when ECE exceeds 0.04;
- review blocks when Brier does not beat all benchmarks;
- review blocks when EV/Edge CI crosses zero or positive-Edge window ratio is
  below 0.75;
- model, feature, time-protocol, payout, and schema versions enter the state
  hash;
- state writes are locked, atomic, and idempotent;
- automatic Paper and Live registration remain impossible.

**Step 2: Run and verify RED**

Run:

```bash
cargo test --test cross_market_fusion_state
cargo test config::tests:: --lib
```

Expected: failure because persistent fusion governance does not exist.

**Step 3: Implement the state machine**

Use stages:

```text
CollectingCalibration
MarkovFrozen
FusionTraining
FutureValidating
QualifiedForReview
RejectedByEvidence
DriftBlocked
```

Persist consumed event IDs and processed window boundaries. Reject a window
whose expected M0/M3/M5/M8 opportunities are not fully present.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test --test cross_market_fusion_state
cargo test config::tests:: --lib
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/config/research.rs src/config/tests.rs config.yaml src/research/cross_market_fusion_state.rs src/research/cross_market_fusion.rs tests/cross_market_fusion_state.rs
git commit -m "feat: govern cross market fusion promotion"
```

### Task 11: Replay, Failure, And No-Leakage Integration Tests

**Files:**
- Create: `tests/poly_two_leg_replay.rs`
- Modify: `tests/governance_risk_slo_replay.rs`
- Modify: `tests/microstructure_research.rs`

**Step 1: Write end-to-end replay cases**

Build deterministic fixtures for:

1. C1 Down by a large amount, C2 Up by a small amount, ten-minute outcome
   Down. Assert direct binary multiplication would be wrong and Markov path is
   correct.
2. Poly moves first and Binance confirms later. Assert `PolyLeading`.
3. Binance moves first, Poly catches up. Assert `BinanceLeading`.
4. Poly is extreme while Binance remains contradictory and the historical
   conditional likelihood supports reversal. Assert Research guidance only.
5. C2 quote appears before M5 in the fixture. Assert future-leak rejection.
6. Sleep creates missing phases and late settlement. Assert the event is
   excluded from training and frozen windows.
7. Storage or fusion report failure. Assert liquidity and ten-minute v2
   collection continue.

**Step 2: Run and verify RED**

Run:

```bash
cargo test --test poly_two_leg_replay
cargo test --test governance_risk_slo_replay
```

Expected: failures until the complete flow is wired.

**Step 3: Complete the smallest missing integration paths**

Do not weaken quality gates to make fixtures pass. Keep display and strategy
behavior unchanged.

**Step 4: Run and verify GREEN**

Run:

```bash
cargo test --test poly_two_leg_replay
cargo test --test governance_risk_slo_replay
cargo test --test microstructure_research
```

Expected: PASS.

**Step 5: Commit**

```bash
git add tests/poly_two_leg_replay.rs tests/governance_risk_slo_replay.rs tests/microstructure_research.rs
git commit -m "test: verify two-leg probability fusion replay"
```

### Task 12: Full Verification And Shadow Launch

**Files:**
- Modify: `README.md`
- Modify: `docs/trading-system-architecture.mmd`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Document the probability channels and safety status**

Document:

```text
Poly-only != Binance-only != fused
M0/M3 cannot use C2
Research-only
fixed +0.8/-1 payoff
promotion thresholds
new paths and reports
```

**Step 2: Run formatting and focused suites**

Run:

```bash
cargo fmt --check
cargo test poly_two_leg
cargo test poly_markov
cargo test cross_market_fusion
cargo test ten_minute
```

Expected: PASS.

**Step 3: Run the full suite**

Run:

```bash
cargo test
```

Expected: all non-ignored tests PASS.

**Step 4: Start one clean Research-only smoke run**

Run:

```bash
bash scripts/start_all_strategy_research.sh
```

Verify:

```text
legacy Alpha/Paper/Live configuration unchanged
ten-minute v2 still updates
two-leg v1 samples update
no future C2 quote in M0/M3
current health remains High/execution_grade
new model/action state remains Research-only
```

**Step 5: Commit**

```bash
git add README.md docs/trading-system-architecture.mmd scripts/start_all_strategy_research.sh tests/start_services_script.rs
git commit -m "docs: add two-leg probability fusion research pipeline"
```

## Promotion Checklist

Do not merge the new probability into a ten-minute v3 decision surface until:

- at least 300 clean calibration events are frozen;
- at least 500 later independent validation events exist;
- every UTC session has representative evidence;
- out-of-sample ECE is at most 0.04;
- DBN Brier beats Poly-only, Binance-only, base-rate, and Logistic/GAM;
- fixed-payoff EV and Edge confidence lower bounds are positive;
- at least 75% of independent two-hour validation windows have positive Edge;
- no unresolved future-leak, sleep-gap, or contract-clock audit finding exists;
- the user explicitly approves the transition from Research to Paper.
