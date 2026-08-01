# Ten-Minute Pricing Event Metrics Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the ten-minute pricing report use one frozen first-actionable entry per independent event for strategy performance while retaining M0/M3/M5/M8 observations as explicitly labeled path diagnostics.

**Architecture:** Keep collection and settlement unchanged. Refactor only `src/research/ten_minute_pricing.rs`: build path-calibration metrics from all rows, build strategy metrics from the first threshold-crossing row in each chronologically ordered event, add phase/current-side diagnostics, and replace the defective bootstrap index generator. Preserve existing JSON fields for compatibility and add schema-v2 fields for the corrected semantics.

**Tech Stack:** Rust, Serde JSON reports, existing event-contract payoff helpers, built-in unit tests, Cargo.

---

### Task 1: Freeze one strategy entry per event

**Files:**
- Modify: `src/research/ten_minute_pricing.rs:77-120`
- Test: `src/research/ten_minute_pricing.rs:780-930`

**Step 1: Write the failing tests**

Add fixtures with four path rows per event and tests equivalent to:

```rust
#[test]
fn strategy_metrics_freeze_the_first_actionable_sample_per_event() {
    let mut input = records(20, 4);
    let evaluation_event = 10;
    set_path(
        &mut input,
        evaluation_event,
        &[(0.50, true), (0.70, false), (0.30, true), (0.20, true)],
    );

    let report = build_report(&input, 0.5);

    assert_eq!(report.evaluation.entry_events, 10);
    assert_eq!(report.evaluation.entry_wins, 9);
    assert_eq!(report.evaluation.path_actionable_rows, 39);
    assert_eq!(report.evaluation.path_directional_wins, 38);
}

#[test]
fn event_without_threshold_crossing_has_no_strategy_entry() {
    let mut input = records(20, 1);
    set_event_probability(&mut input, 10, 0.50);

    let report = build_report(&input, 0.5);

    assert_eq!(report.evaluation.independent_events, 10);
    assert_eq!(report.evaluation.entry_events, 9);
}
```

The first test must make a later path reversal visible while proving that it
does not replace or multiply the event entry.

**Step 2: Run the focused tests and verify RED**

Run:

```bash
cargo test research::ten_minute_pricing::tests::strategy_metrics_freeze_the_first_actionable_sample_per_event
cargo test research::ten_minute_pricing::tests::event_without_threshold_crossing_has_no_strategy_entry
```

Expected: compilation/test failure because the new event-entry fields do not
exist.

**Step 3: Implement the minimal event-entry metrics**

Add compatibility-safe fields to `TenMinutePricingSegmentReport`:

```rust
pub path_actionable_rows: usize,
pub path_directional_wins: usize,
pub path_directional_accuracy: Option<f64>,
pub entry_events: usize,
pub entry_wins: usize,
pub entry_win_rate: Option<f64>,
pub entry_expectancy_r: Option<f64>,
pub entry_bootstrap_ev_ci_low: Option<f64>,
pub entry_bootstrap_ev_ci_high: Option<f64>,
```

Keep the existing `actionable_rows`, `directional_wins`,
`directional_win_rate`, `expectancy_r`, and bootstrap fields populated as
aliases for compatibility, but document and format them as path metrics until
consumers migrate.

Extract a helper:

```rust
fn first_actionable_result(
    event: &[PricingMarkoutRecord],
) -> Option<(&PricingMarkoutRecord, f64)> {
    event
        .iter()
        .min_by_key(|record| record.sample_time_ms)
        .and_then(|_| {
            event
                .iter()
                .filter_map(|record| directional_result(record).map(|result| (record, result)))
                .min_by_key(|(record, _)| record.sample_time_ms)
        })
}
```

Build entry results once per event and compute entry win rate, entry EV, and
entry bootstrap interval from those results only.

**Step 4: Run the focused tests and verify GREEN**

Run the two commands from Step 2.

Expected: both pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_pricing.rs
git commit -m "fix: score ten minute entries per event"
```

### Task 2: Make event entries the primary promotion and terminal metric

**Files:**
- Modify: `src/research/ten_minute_pricing.rs:419-505`
- Test: `src/research/ten_minute_pricing.rs:780-930`

**Step 1: Write the failing tests**

Add:

```rust
#[test]
fn formatted_report_separates_entries_from_path_observations() {
    let report = build_report(&records(20, 4), 0.5);
    let output = format_ten_minute_pricing_report(&report);

    assert!(output.contains("entries="));
    assert!(output.contains("path_obs="));
    assert!(output.contains("rolling_holdout"));
    assert!(!output.contains("trades="));
}

#[test]
fn promotion_uses_entry_payoff_not_repeated_path_payoff() {
    let mut input = calibrated_promotable_fixture();
    make_first_entries_negative_and_later_paths_positive(&mut input);

    let report = build_report(&input, 0.5);

    assert!(report.evaluation.path_expectancy_r.unwrap() > 0.0);
    assert!(report.evaluation.entry_expectancy_r.unwrap() < 0.0);
    assert!(!report.promotion_ready);
    assert!(report.promotion_blockers.contains(
        &"oos_entry_expectancy_not_positive".to_string()
    ));
}
```

**Step 2: Run the focused tests and verify RED**

Run each new test with `cargo test <full-test-name>`.

Expected: formatted output still says `trades`; promotion still reads path EV.

**Step 3: Implement minimal output and promotion changes**

- Increment report schema to `ten_minute_pricing_report.v2`.
- Add a top-level disclosure field:

```rust
pub validation_mode: String,
```

Set it to `rolling_chronological_holdout_not_frozen`.

- Change promotion payoff blockers to use:
  - `entry_expectancy_r`
  - `entry_bootstrap_ev_ci_low`
  - event-entry two-hour stability
- Format primary strategy output as:

```text
entries=<wins>/<events> entry_win=<rate> entry_EV=<value> entry_CI=<interval>
path_obs=<wins>/<rows> path_acc=<rate>
```

- Do not print `trades=` for path rows.

**Step 4: Run focused tests and verify GREEN**

Expected: both pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_pricing.rs
git commit -m "fix: report ten minute event performance honestly"
```

### Task 3: Add phase and current-side baseline diagnostics

**Files:**
- Modify: `src/research/ten_minute_pricing.rs:77-120`
- Modify: `src/research/ten_minute_pricing.rs:524-610`
- Test: `src/research/ten_minute_pricing.rs:780-960`

**Step 1: Write the failing test**

Add a fixture with samples at M0/M3/M5/M8 and assert:

```rust
#[test]
fn report_separates_phase_paths_and_current_side_baseline() {
    let report = build_report(&phase_fixture(), 0.5);
    let phases = &report.evaluation.phase_diagnostics;

    assert_eq!(phases.len(), 4);
    assert_eq!(phases[0].phase_minute, 0);
    assert_eq!(phases[1].phase_minute, 3);
    assert_eq!(phases[2].phase_minute, 5);
    assert_eq!(phases[3].phase_minute, 8);
    assert_eq!(phases[3].current_side_observations, 10);
    assert_eq!(phases[3].current_side_wins, 8);
}
```

**Step 2: Run the focused test and verify RED**

Expected: `phase_diagnostics` and its schema do not exist.

**Step 3: Implement phase diagnostics**

Add:

```rust
#[derive(Debug, Clone, Serialize)]
pub struct TenMinutePhaseDiagnostic {
    pub phase_minute: i64,
    pub observations: usize,
    pub actionable_path_observations: usize,
    pub actionable_path_wins: usize,
    pub actionable_path_accuracy: Option<f64>,
    pub current_side_observations: usize,
    pub current_side_wins: usize,
    pub current_side_accuracy: Option<f64>,
}
```

Derive phase from `target_markout_ms - 600_000`, use only phases
`[0, 3, 5, 8]`, and compute the current-side direction from context
`distance_to_strike_bps` when available. If context is unavailable, omit that
row from the current-side baseline rather than guessing from future outcome.

**Step 4: Run the focused test and verify GREEN**

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_pricing.rs
git commit -m "feat: add ten minute phase baselines"
```

### Task 4: Repair deterministic bootstrap sampling

**Files:**
- Modify: `src/research/ten_minute_pricing.rs:680-702`
- Test: `src/research/ten_minute_pricing.rs:780-980`

**Step 1: Write failing regression tests**

Add:

```rust
#[test]
fn bootstrap_interval_does_not_collapse_for_heterogeneous_eight_events() {
    let values = [-1.0, -1.0, 0.8, 0.8, 0.8, 0.8, 0.8, 0.8];
    let (low, high) = bootstrap_mean_ci(&values, 2_000, 0x1234);
    assert!(low.unwrap() < high.unwrap());
}

#[test]
fn bootstrap_interval_does_not_collapse_for_heterogeneous_sixteen_events() {
    let mut values = vec![0.8; 16];
    values[0] = -1.0;
    values[1] = -1.0;
    let (low, high) = bootstrap_mean_ci(&values, 2_000, 0x5678);
    assert!(low.unwrap() < high.unwrap());
}
```

**Step 2: Run tests and verify RED**

Expected: at least the power-of-two regression fails because the current LCG
low-bit modulo sequence produces identical resamples.

**Step 3: Implement deterministic mixed sampling**

Add:

```rust
fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

fn sample_index(state: &mut u64, len: usize) -> usize {
    (((splitmix64(state) as u128) * (len as u128)) >> 64) as usize
}
```

Use `sample_index` in `bootstrap_mean_ci`.

**Step 4: Run tests and verify GREEN**

Expected: both pass and repeated calls with the same seed remain deterministic.

**Step 5: Commit**

```bash
git add src/research/ten_minute_pricing.rs
git commit -m "fix: repair ten minute bootstrap sampling"
```

### Task 5: Verify compatibility and the complete project

**Files:**
- Modify if required: `src/research/ten_minute_pricing.rs`

**Step 1: Run the focused module tests**

```bash
cargo test research::ten_minute_pricing
```

Expected: all pass.

**Step 2: Generate a report from the current clean-generation CSV**

```bash
target/debug/trading_system ten-minute-pricing-report \
  --config config.yaml \
  --path logs/ten_minute_pricing_markouts_v4.csv \
  --output-json /tmp/ten_minute_pricing_event_metrics.json.gz
```

Expected:

- terminal output contains `entries=`
- terminal output contains `path_obs=`
- terminal output contains `rolling_holdout`
- terminal output does not contain `trades=`
- event-entry count is no larger than independent event count
- heterogeneous 8/16-event confidence intervals are not forced to identical
  endpoints

**Step 3: Run formatting and the full test suite**

```bash
cargo fmt --check
cargo test
```

Expected: zero failures.

**Step 4: Review the final diff**

```bash
git diff --check
git diff -- src/research/ten_minute_pricing.rs
git status --short
```

Expected: no whitespace errors; unrelated dirty files remain untouched.

**Step 5: Commit final compatibility cleanup if needed**

```bash
git add src/research/ten_minute_pricing.rs
git commit -m "test: verify ten minute event metrics"
```

