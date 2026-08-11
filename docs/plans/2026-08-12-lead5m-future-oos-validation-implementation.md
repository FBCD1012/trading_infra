# Lead5m Future OOS Validation Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a restart-safe, research-only Lead5m signal validator that scores only strictly post-freeze exact ten-minute events from the existing Poly two-leg markout stream.

**Architecture:** A new research module owns frozen identity, admission, append-only events, deterministic metrics, hard gates, and atomic state/report persistence. A nested CLI command owns init/update/status operations, and a thin launcher may poll the updater without starting another market collector. Existing M0, Crowd Entry, Alpha, Paper, and Live artifacts remain untouched.

**Tech Stack:** Rust, serde/serde_json, clap, existing CSV and atomic JSON storage helpers, SHA-256, deterministic one-hour block bootstrap, existing Poly two-leg archive loader.

---

Implementation must follow `@superpowers:test-driven-development` and the
research constraints in `@trading-system-engineering`. Before completion use
`@superpowers:verification-before-completion`.

### Task 1: Preserve The Source Lineage Needed By OOS Admission

**Files:**

- Modify: `src/research/poly_two_leg_report.rs`
- Test: `tests/poly_two_leg_report.rs`

**Step 1: Write the failing parser test**

Add `loader_preserves_raw_probability_and_protocol_lineage_for_future_oos`.
Build one `poly_two_leg_markout.v3` fixture row containing:

```rust
binance_raw_up_probability = "0.537"
protocol_version = "poly-two-leg-time-v1"
feature_version = "poly-two-leg-context-v3-anchor"
```

Assert the loaded row retains all three values. Add a second malformed row and
assert a typed parser-rejection count names the failure instead of only
incrementing an anonymous total.

**Step 2: Run the test to verify it fails**

Run:

```bash
cargo test --test poly_two_leg_report loader_preserves_raw_probability_and_protocol_lineage_for_future_oos -- --exact
```

Expected: FAIL because `PolyTwoLegReportRow` and the load summary do not expose
the required fields and rejection reason.

**Step 3: Implement the minimal typed lineage**

Extend `PolyTwoLegReportRow` with:

```rust
pub binance_raw_up_probability: Option<f64>,
pub protocol_version: String,
pub feature_version: String,
```

Add a stable `PolyTwoLegParseRejectionReasonV1` enum and
`rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>` to
`LoadedPolyTwoLegMarkouts`. Change the internal parser from an unlabelled
`Option` to a typed result while preserving the existing `rejected_rows`
total. Keep unsupported schema, settlement source/protocol, malformed required
field, and invalid numeric value distinct.

Update `from_complete_event` and existing fixtures with explicit research
lineage. Do not loosen the current strict `AggTradeLast` settlement checks.

**Step 4: Run the focused suite**

Run:

```bash
cargo test --test poly_two_leg_report
```

Expected: all Poly two-leg report tests PASS.

**Step 5: Commit**

```bash
git add src/research/poly_two_leg_report.rs tests/poly_two_leg_report.rs
git commit -m "feat: preserve Lead5m OOS source lineage"
```

### Task 2: Define And Initialize An Immutable Future-OOS Identity

**Files:**

- Create: `src/research/ten_minute_m0_lead5m_oos.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/ten_minute_m0_lead5m_oos.rs`

**Step 1: Write the failing initialization tests**

Add these tests:

```rust
#[test]
fn initialization_freezes_reference_identity_and_uses_no_historical_outcome() { /* ... */ }

#[test]
fn initialization_rejects_a_freeze_clock_before_the_reference_cutoff() { /* ... */ }

#[test]
fn changed_identity_cannot_reopen_an_existing_state() { /* ... */ }
```

Use local fixture directories only. Assert initialization freezes:

- reference dataset and manifest hashes;
- core CSV hash;
- `frozen_at_ms`;
- exact horizon, capture delay, quote age, spread, protocol and feature IDs;
- fixed `0.5` and reference-training-rate baselines;
- training-only volatility tertile boundaries;
- sample/coverage/calibration/bootstrap gates.

Assert the initial state has zero admitted events and does not read an outcome
whose signal time is at or before the freeze clock.

**Step 2: Run the tests to verify they fail**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos initialization_ -- --nocapture
```

Expected: compile failure because the new module and types do not exist.

**Step 3: Implement the frozen types and initializer**

Create the following public research types, all with versioned serde schemas:

```rust
pub struct Lead5mFutureRequirementsV1 { /* all frozen hard gates */ }
pub struct Lead5mFutureIdentityV1 { /* hashes, clocks, protocols, limits */ }
pub struct Lead5mFutureEventV1 { /* admitted immutable event facts */ }
pub enum Lead5mFutureReadinessV1 {
    WaitingFutureSamples,
    Accumulating,
    RankingSignalPassed,
    SignalFailed,
}
pub struct Lead5mFutureStateV1 { /* identity, consumed IDs, audit counts */ }
pub struct Lead5mFutureReportV1 { /* coverage, metrics, blockers */ }
```

Implement:

```rust
pub fn initialize_lead5m_future_oos(
    reference_dataset_dir: &Path,
    poly_markouts_path: &Path,
    output_dir: &Path,
    frozen_at_ms: i64,
    max_spread: f64,
    requirements: &Lead5mFutureRequirementsV1,
) -> anyhow::Result<Lead5mFutureStateV1>
```

Load and hash the verified `lead5m_real_*` manifest. Derive the frozen constant
and volatility boundaries only from reference `training` rows matched to their
exact M0 Poly rows. Require `frozen_at_ms >= poly_source_cutoff_ms`, finite
thresholds, strictly ordered volatility boundaries, and enough training
coverage to freeze them. Write empty state/report atomically; do not create an
event CSV until an event is admitted.

If the output directory already contains a state, accept only byte-equivalent
identity and otherwise fail without mutation.

**Step 4: Run the focused tests**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos initialization_
```

Expected: all initialization tests PASS.

**Step 5: Commit**

```bash
git add src/research/mod.rs src/research/ten_minute_m0_lead5m_oos.rs tests/ten_minute_m0_lead5m_oos.rs
git commit -m "feat: freeze Lead5m future OOS identity"
```

### Task 3: Admit Only Exact Strictly Future Events

**Files:**

- Modify: `src/research/ten_minute_m0_lead5m_oos.rs`
- Modify: `tests/ten_minute_m0_lead5m_oos.rs`

**Step 1: Write the failing admission table test**

Add `future_admission_is_exact_causal_and_audited`. The table must cover:

```rust
struct Case {
    name: &'static str,
    mutate: fn(&mut PolyTwoLegReportRow),
    expected: Result<(), Lead5mFutureRejectionReasonV1>,
}
```

Include valid, non-M0, signal-at-freeze, target-at-freeze, wrong 600-second
window, late, flat, unresolved, missing active quote, future/negative quote
age, stale quote, wide spread, missing raw structural probability, missing
volatility, wrong protocol, wrong feature version, and target mismatch cases.

Add `same_window_source_specific_event_ids_share_one_canonical_identity` to
ensure exact window identity is used without requiring source event-ID strings
to match.

**Step 2: Run the admission tests to verify they fail**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos future_admission_is_exact_causal_and_audited -- --exact
```

Expected: FAIL because admission and rejection types are missing.

**Step 3: Implement minimal admission**

Add a stable serializable `Lead5mFutureRejectionReasonV1` and:

```rust
pub fn admit_future_row(
    row: &PolyTwoLegReportRow,
    identity: &Lead5mFutureIdentityV1,
) -> Result<Lead5mFutureEventV1, Lead5mFutureRejectionReasonV1>
```

Use canonical identity `window_start_ms` plus exact target, not nearest-time
matching and not source-specific event ID equality. Derive quote event time as
`sample_time_ms - active_leg_quote_age_ms` only after proving the age is
non-negative. Map WIN/LOSS to `actual_up`; reject FLAT from scoring.

Classify session and volatility using frozen definitions and store both labels
on the admitted event. Do not calculate or fit a new probability.

**Step 4: Run the focused suite**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos future_admission_
cargo test --test ten_minute_m0_lead5m_oos same_window_source_specific_event_ids_share_one_canonical_identity -- --exact
```

Expected: all admission tests PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_lead5m_oos.rs tests/ten_minute_m0_lead5m_oos.rs
git commit -m "feat: enforce causal Lead5m future admission"
```

### Task 4: Make Event Persistence Restart-Safe And Idempotent

**Files:**

- Modify: `src/research/ten_minute_m0_lead5m_oos.rs`
- Modify: `tests/ten_minute_m0_lead5m_oos.rs`

**Step 1: Write the failing persistence tests**

Add:

```rust
#[test]
fn repeated_update_scores_each_event_exactly_once() { /* ... */ }

#[test]
fn crash_after_event_append_recovers_without_duplicate() { /* ... */ }

#[test]
fn conflicting_duplicate_fails_without_replacing_state() { /* ... */ }

#[test]
fn active_and_rotated_sources_do_not_double_count() { /* ... */ }
```

Simulate the crash by appending a valid event row but leaving the state one
generation behind. Assert the next update reconciles the event CSV before
consuming new source rows.

**Step 2: Run the tests to verify they fail**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos repeated_update_scores_each_event_exactly_once -- --exact
cargo test --test ten_minute_m0_lead5m_oos crash_after_event_append_recovers_without_duplicate -- --exact
```

Expected: FAIL because update and persistence are not implemented.

**Step 3: Implement lock, append, reconciliation, and atomic publication**

Implement:

```rust
pub fn update_lead5m_future_oos(
    poly_markouts_path: &Path,
    output_dir: &Path,
) -> anyhow::Result<Lead5mFutureUpdateResultV1>
```

Acquire a single-writer lock adjacent to the state. Read and validate frozen
identity before source outcomes enter the evaluator. Load the append-only event
CSV into a canonical-ID map, compare every duplicate's deterministic event
hash, and reconcile state consumption from the CSV.

For each newly admitted event:

1. append and flush its event row;
2. update in-memory consumed identity and rejection audit;
3. derive the complete report from the durable event set;
4. atomically replace report and then state.

Preserve a stable CSV header. Rotate or reject incompatible headers using the
existing CSV policy; never silently mix schemas. Source loader rejections are
copied into named report counters but never metric denominators.

**Step 4: Run the persistence tests**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos repeated_update_scores_each_event_exactly_once -- --exact
cargo test --test ten_minute_m0_lead5m_oos crash_after_event_append_recovers_without_duplicate -- --exact
cargo test --test ten_minute_m0_lead5m_oos conflicting_duplicate_fails_without_replacing_state -- --exact
cargo test --test ten_minute_m0_lead5m_oos active_and_rotated_sources_do_not_double_count -- --exact
```

Expected: all persistence tests PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_lead5m_oos.rs tests/ten_minute_m0_lead5m_oos.rs
git commit -m "feat: persist Lead5m OOS events idempotently"
```

### Task 5: Score Ranking, Probability Quality, Coverage, And Slices

**Files:**

- Modify: `src/research/ten_minute_m0_lead5m_oos.rs`
- Modify: `tests/ten_minute_m0_lead5m_oos.rs`

**Step 1: Write deterministic metric and gate tests**

Add:

```rust
#[test]
fn one_hour_block_bootstrap_is_deterministic_and_resamples_hours() { /* ... */ }

#[test]
fn auc_without_probability_improvement_remains_accumulating() { /* ... */ }

#[test]
fn every_quality_and_coverage_gate_is_required_for_signal_pass() { /* ... */ }

#[test]
fn completed_bad_cohort_becomes_signal_failed() { /* ... */ }
```

Use synthetic events spanning all sessions and volatility buckets. Construct
separate cases where only AUC passes, only Brier passes, only Log Loss passes,
one session is missing, one volatility bucket is missing, calibration is too
steep, high-confidence predictions are wrong, and one populated slice degrades.

**Step 2: Run the tests to verify they fail**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos one_hour_block_bootstrap_is_deterministic_and_resamples_hours -- --exact
cargo test --test ten_minute_m0_lead5m_oos every_quality_and_coverage_gate_is_required_for_signal_pass -- --exact
```

Expected: FAIL because report metrics and gates are incomplete.

**Step 3: Implement deterministic reports**

Compute on identical paired events:

- active quote, fixed `0.5`, frozen training rate, and raw structural Brier;
- the corresponding Log Loss;
- exact tie-aware binary AUC;
- ten-bin ECE and logistic calibration intercept/slope;
- high-confidence count, accuracy, confidence, and calibration gap;
- session and frozen volatility counts and metrics;
- first/last target and elapsed hours;
- one-hour bucket block-bootstrap intervals for AUC and paired score
  improvements against every baseline.

Keep the bootstrap seed and iteration count in frozen identity. An hour with
multiple events is one resampling block. Report unavailable intervals as
`None`; never substitute zero.

Readiness rules:

```rust
WaitingFutureSamples => events == 0
Accumulating => events/coverage incomplete or any gate not yet conclusively pass/fail
RankingSignalPassed => every frozen gate passes
SignalFailed => minimum events, span, and slice coverage are complete but a quality gate fails
```

Blockers must name the exact comparator or slice, for example
`active_quote_brier_not_better_than_raw_structural` and
`session:asia_events<50`.

**Step 4: Run the complete module suite**

Run:

```bash
cargo test --test ten_minute_m0_lead5m_oos
```

Expected: all Lead5m future-OOS tests PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_lead5m_oos.rs tests/ten_minute_m0_lead5m_oos.rs
git commit -m "feat: gate Lead5m future OOS signal quality"
```

### Task 6: Add Init, Update, And Read-Only Status CLI

**Files:**

- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `src/app/ten_minute_m0_lead5m_oos_cli.rs`
- Modify: `src/app.rs`
- Test: `tests/ten_minute_m0_cli.rs`

**Step 1: Write failing CLI parsing and wording tests**

Add parser coverage for:

```text
ten-minute-m0-lead5m-oos init
ten-minute-m0-lead5m-oos update
ten-minute-m0-lead5m-oos status
```

Required init arguments:

```text
--reference-dataset-dir PATH
--poly-markouts PATH
--output-dir PATH
```

Optional init arguments are `--freeze-at-ms` and `--max-spread` with the
production default `0.10`. Update requires source and output paths. Status
requires only output directory and accepts `--watch` plus `--interval-ms`.

Add format assertions for the four approved labels and assert no output says
`模型已验证`, `UP`, `DOWN`, `买`, `卖`, Paper eligibility, or Live eligibility.

**Step 2: Run the CLI tests to verify they fail**

Run:

```bash
cargo test --bin trading_system lead5m_oos
cargo test --test ten_minute_m0_cli lead5m_oos
```

Expected: FAIL because the command and formatter do not exist.

**Step 3: Implement the nested command and formatter**

Add:

```rust
TenMinuteM0Lead5mOos {
    #[command(subcommand)]
    command: TenMinuteM0Lead5mOosCommand,
}
```

Dispatch init/update to the research module. Default omitted freeze time to the
current UTC millisecond only inside init. Status reads report/state without a
lock or mutation and prints:

- frozen identity and start clock;
- event and 48-hour progress;
- session and volatility coverage;
- active/baseline Brier, Log Loss, AUC and confidence intervals;
- calibration/high-confidence diagnostics;
- every blocker and the research-only safety label.

Watch mode rereads the report; it must not invoke update or start collectors.

**Step 4: Run CLI and module tests**

Run:

```bash
cargo test --bin trading_system lead5m_oos
cargo test --test ten_minute_m0_cli lead5m_oos
cargo test --test ten_minute_m0_lead5m_oos
```

Expected: all selected tests PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/app.rs src/app/ten_minute_m0_lead5m_oos_cli.rs tests/ten_minute_m0_cli.rs
git commit -m "feat: expose Lead5m future OOS CLI"
```

### Task 7: Add A Thin Research Watcher And Operator Documentation

**Files:**

- Create: `scripts/start_lead5m_future_oos.sh`
- Modify: `tests/start_services_script.rs`
- Modify: `docs/operations/ten-minute-m0-probability.md`

**Step 1: Write the failing launcher contract test**

Add `lead5m_future_oos_launcher_reuses_existing_poly_markouts_and_release_binary`.
Assert the script:

- has valid Bash syntax;
- refuses a missing release binary;
- accepts explicit markout and output paths;
- runs one updater at a time;
- uses interruptible polling and forwards termination;
- invokes the read-only status formatter after update;
- contains no Cargo build, market collector, Paper, or Live command.

**Step 2: Run the test to verify it fails**

Run:

```bash
cargo test --test start_services_script lead5m_future_oos_launcher_reuses_existing_poly_markouts_and_release_binary -- --exact
```

Expected: FAIL because the launcher does not exist.

**Step 3: Implement the launcher and document exact operations**

The launcher defaults to:

```text
poly markouts: /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv
output: /Users/dongqing/trading_system/logs/lead5m_future_oos_v1
```

It repeatedly invokes `update`, then one-shot `status`, with an interruptible
interval. It never initializes state implicitly; the operator must run init
once and inspect the printed frozen identity.

Document:

1. build release;
2. temporary dry-run init/update/status;
3. one-time real init;
4. watcher start and stop;
5. artifact paths and all state meanings;
6. proof that passing validates only a signal channel.

**Step 4: Run script and CLI tests**

Run:

```bash
bash -n scripts/start_lead5m_future_oos.sh
cargo test --test start_services_script lead5m_future_oos
cargo test --test ten_minute_m0_cli lead5m_oos
```

Expected: all selected checks PASS.

**Step 5: Commit**

```bash
git add scripts/start_lead5m_future_oos.sh tests/start_services_script.rs docs/operations/ten-minute-m0-probability.md
git commit -m "feat: operate Lead5m future OOS validation"
```

### Task 8: Run Full Regression And Release Verification

**Files:**

- Verify only; modify files only if a failing test exposes a real defect.

**Step 1: Run formatting and focused suites**

Run separately:

```bash
cargo fmt --all -- --check
cargo test --test poly_two_leg_report
cargo test --test ten_minute_m0_lead5m
cargo test --test ten_minute_m0_lead5m_oos
cargo test --test ten_minute_m0_cli
cargo test --test start_services_script
```

Expected: every command exits zero.

**Step 2: Run all targets**

```bash
cargo test --all-targets
```

Expected: no failures; only the existing explicitly ignored large historical
research tests may remain ignored.

**Step 3: Build a fresh release binary**

```bash
cargo build --release
```

Expected: optimized build completes without error.

**Step 4: Check the final diff**

```bash
git diff --check
git status --short
```

Expected: no whitespace errors. Generated test or research artifacts are not
staged.

**Step 5: Commit any verification-only correction**

If and only if verification required a correction:

```bash
git add <exact corrected source and test files>
git commit -m "fix: verify Lead5m future OOS workflow"
```

### Task 9: Prove No Backfill, Then Initialize The Real Future Boundary

**Files:**

- Generate under: `/private/tmp/lead5m-oos-dryrun.*`
- Generate after verification under: `/Users/dongqing/trading_system/logs/lead5m_future_oos_v1`

**Step 1: Create a temporary dry-run directory**

```bash
mktemp -d /private/tmp/lead5m-oos-dryrun.XXXXXX
```

Use the resulting explicit path in every following dry-run argument.

**Step 2: Initialize the dry-run strictly after all existing source rows**

Run the release CLI with:

```text
reference dataset: /Users/dongqing/trading_system/artifacts/ten_minute_m0/lead5m/lead5m_real_20260812_v2
poly markouts: /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv
freeze clock: current UTC milliseconds
output: the temporary directory
```

Expected: identity is printed, zero events are admitted at initialization, and
the status is `等待未来样本`.

**Step 3: Run one dry-run update and inspect the artifacts**

Expected:

- every pre-freeze historical row is excluded from metrics;
- event count remains zero unless a genuinely later event settled during the
  test;
- state and report identity match;
- no model JSON is created;
- configured M0, Crowd Entry, Paper, and Live artifact hashes are unchanged.

**Step 4: Initialize the real state once**

After recording hashes of existing configured research artifacts, run init
with no `--freeze-at-ms`, explicit real output directory, and the same verified
reference/source paths. Print and record the returned `frozen_at_ms`, identity
hash, initial event count, and blockers.

Do not replace an existing real state. If the directory already exists, verify
its identity and continue only when it is exactly the intended state.

**Step 5: Run one real update and one-shot status**

Expected: historical backfill remains zero, only strictly future settled events
appear, and the status is waiting or accumulating. Do not start Paper or Live.

**Step 6: Commit the implementation completion record**

Update the operations document with the real freeze clock, identity hash,
initial source high-water mark, and dry-run evidence, then:

```bash
git add docs/operations/ten-minute-m0-probability.md
git commit -m "docs: record Lead5m future OOS freeze"
```
