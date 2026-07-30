# Alpha Window Event Lifecycle Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace snapshot-level Alpha re-triggering with one durable trigger per rule and direction inside each exchange-aligned ten-minute window, while retaining every simultaneous rule and recording the full post-trigger path.

**Architecture:** Add a pure, long-lived `AlphaWindowEventTracker` in the Alpha layer. Runtime evaluation continues producing instantaneous `AlphaCandidate.matched` values, while the tracker converts first matches into durable child triggers under one parent market-window event and emits an observation on every scan. Paper registration and the event tape consume only `triggered_now`, and settlement uses the parent window's fixed end.

**Tech Stack:** Rust, Serde, Chrono, existing Alpha registry, app runtime, settlement kernel, append-only CSV storage.

---

### Task 1: Add the aligned-window Alpha event domain model

**Files:**
- Create: `src/alpha/window_event.rs`
- Modify: `src/alpha/mod.rs`

**Step 1: Write the failing tests**

Add unit tests in `src/alpha/window_event.rs` for the wished-for API:

```rust
#[test]
fn repeated_raw_matches_create_one_trigger_in_the_same_window() {
    let mut tracker = AlphaWindowEventTracker::default();

    let first = tracker.observe("BTCUSDT", 399_000, 100.0, &[matched(MsrRevLong, Long)]);
    let miss = tracker.observe("BTCUSDT", 400_000, 99.0, &[missed(MsrRevLong, Long)]);
    let rebound = tracker.observe("BTCUSDT", 401_000, 101.0, &[matched(MsrRevLong, Long)]);

    assert_eq!(first.triggered_now.len(), 1);
    assert!(miss.triggered_now.is_empty());
    assert!(rebound.triggered_now.is_empty());
    assert_eq!(rebound.event.triggers.len(), 1);
    assert_eq!(rebound.event.triggers[0].raw_match_transitions, 2);
}

#[test]
fn next_aligned_window_allows_a_new_trigger() {
    let mut tracker = AlphaWindowEventTracker::default();
    tracker.observe("BTCUSDT", 599_000, 100.0, &[matched(MsrRevLong, Long)]);

    let next = tracker.observe("BTCUSDT", 600_000, 101.0, &[matched(MsrRevLong, Long)]);

    assert_eq!(next.event.window_start_ms, 600_000);
    assert_eq!(next.event.window_end_ms, 1_200_000);
    assert_eq!(next.triggered_now.len(), 1);
}

#[test]
fn simultaneous_rules_are_all_retained_and_classified() {
    let mut tracker = AlphaWindowEventTracker::default();
    let confluence = tracker.observe(
        "BTCUSDT",
        10_000,
        100.0,
        &[
            matched(MsrRevLong, Long),
            matched(R2lHqPbDeep, Long),
        ],
    );
    assert_eq!(confluence.event.triggers.len(), 2);
    assert_eq!(confluence.event.relation, AlphaTriggerRelation::Confluence);

    let conflict = tracker.observe(
        "BTCUSDT",
        11_000,
        100.5,
        &[matched(S2cShortOiDepthCvd, Short)],
    );
    assert_eq!(conflict.event.triggers.len(), 3);
    assert_eq!(conflict.event.relation, AlphaTriggerRelation::Conflict);
}
```

Also cover:

- an event remains active after the raw predicate misses;
- a later rule joins the existing parent event with its own entry price;
- simultaneous rules share a group ID;
- per-trigger MFE/MAE begins at its own trigger price;
- observation at the exact boundary belongs to the new window.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test alpha::window_event::tests -- --nocapture
```

Expected: compilation fails because `AlphaWindowEventTracker` and related event types do not exist.

**Step 3: Implement the minimal domain model**

Create these serializable types:

```rust
pub const ALPHA_WINDOW_MS: i64 = 10 * 60_000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AlphaTriggerRelation {
    Single,
    Confluence,
    Conflict,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
pub struct AlphaTriggerKey {
    pub rule_id: AlphaRuleId,
    pub direction: MarketDirection,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowTrigger {
    pub trigger_id: String,
    pub rule_id: AlphaRuleId,
    pub rule_label: String,
    pub stage: AlphaRuleStage,
    pub direction: MarketDirection,
    pub triggered_at_ms: i64,
    pub entry_price: f64,
    pub simultaneous_group_id: String,
    pub initial_candidate: AlphaCandidate,
    pub raw_match_now: bool,
    pub raw_match_transitions: u32,
    pub max_favorable_bps: f64,
    pub max_adverse_bps: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowEvent {
    pub event_id: String,
    pub symbol: String,
    pub window_start_ms: i64,
    pub window_end_ms: i64,
    pub relation: AlphaTriggerRelation,
    pub triggers: BTreeMap<AlphaTriggerKey, AlphaWindowTrigger>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AlphaWindowObservation {
    pub event: AlphaWindowEvent,
    pub triggered_now: Vec<AlphaWindowTrigger>,
}
```

The tracker API accepts `(candidate, stage)` inputs so stage remains explicit and does not make the Alpha layer depend on `Config`:

```rust
pub fn observe(
    &mut self,
    symbol: &str,
    observed_at_ms: i64,
    price: f64,
    candidates: &[StagedAlphaCandidate],
) -> Option<AlphaWindowObservation>;
```

Use:

```rust
window_start_ms = observed_at_ms.div_euclid(ALPHA_WINDOW_MS) * ALPHA_WINDOW_MS;
window_end_ms = window_start_ms + ALPHA_WINDOW_MS;
```

Insert every matched candidate whose `(rule_id, direction)` key is absent. Never remove a trigger after a miss. Update `raw_match_now`, transition count, and directional MFE/MAE for existing triggers on every observation.

**Step 4: Run tests to verify GREEN**

Run:

```bash
cargo test alpha::window_event::tests -- --nocapture
```

Expected: all window-event domain tests pass.

**Step 5: Commit**

```bash
git add src/alpha/window_event.rs src/alpha/mod.rs
git commit -m "feat: add aligned alpha window event tracker"
```

### Task 2: Integrate durable event state into runtime decisions

**Files:**
- Modify: `src/types.rs`
- Modify: `src/app.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/app/scan.rs`
- Modify: `src/app/tests/helpers.rs`
- Test: `src/app/tests/scan.rs`

**Step 1: Write the failing integration tests**

Add tests that build an app with MSR and S2C staged as Paper, run observations in one aligned window, and assert:

```rust
assert_eq!(decision.alpha_window_event.as_ref().unwrap().triggers.len(), 2);
assert_eq!(decision.alpha_triggered_now.len(), 2);
assert_eq!(
    decision.alpha_window_event.as_ref().unwrap().relation,
    AlphaTriggerRelation::Conflict
);
```

On a later scan where MSR matches again:

```rust
assert!(decision.alpha_triggered_now.is_empty());
assert!(decision.alpha_window_event.is_some());
```

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test app::tests::scan -- --nocapture
```

Expected: compilation fails because `MarketDecision` has no durable event fields and `App` has no tracker.

**Step 3: Implement runtime ownership**

Add Serde-defaulted fields to `MarketDecision`:

```rust
#[serde(default)]
pub alpha_window_event: Option<AlphaWindowEvent>,
#[serde(default)]
pub alpha_triggered_now: Vec<AlphaWindowTrigger>,
```

Add `AlphaWindowEventTracker` to `App`, initialize it once during bootstrap, and update it after liquidity enrichment and before paper registration/logging:

```rust
let staged_candidates = decision
    .alpha_candidates
    .iter()
    .filter_map(|candidate| {
        self.config.alpha.stage_for_rule_id(candidate.rule_id)
            .map(|stage| StagedAlphaCandidate::new(candidate.clone(), stage))
    })
    .collect::<Vec<_>>();

if let Some(observation) = self.alpha_window_events.observe(
    &self.config.futures_pair,
    observed_at_ms,
    current_price,
    &staged_candidates,
) {
    decision.alpha_triggered_now = observation.triggered_now;
    decision.alpha_window_event = Some(observation.event);
}
```

Do not alter `AlphaCandidate.matched`, Alpha ranking, or Live execution selection.

**Step 4: Run focused tests to verify GREEN**

Run:

```bash
cargo test app::tests::scan -- --nocapture
cargo test --test alpha -- --nocapture
```

Expected: runtime lifecycle tests and existing Alpha selection tests pass.

**Step 5: Commit**

```bash
git add src/types.rs src/app.rs src/app/bootstrap.rs src/app/scan.rs src/app/tests/helpers.rs src/app/tests/scan.rs
git commit -m "feat: retain alpha window events across scans"
```

### Task 3: Register every new Paper trigger and settle at the fixed boundary

**Files:**
- Modify: `src/app/paper.rs`
- Modify: `src/app/paper_settlement.rs`
- Test: `src/app/tests/paper.rs`

**Step 1: Write the failing Paper tests**

Add tests proving:

```rust
#[test]
fn registers_all_simultaneous_paper_triggers() {
    // Decision contains two Paper triggers in alpha_triggered_now.
    app.register_configured_alpha_paper_samples(&decision, DataHealth::Ready, &[]);
    assert_eq!(app.pending_alpha_paper_settlements.len(), 2);
}

#[test]
fn repeated_raw_match_does_not_register_again() {
    // First decision has one triggered_now; second has the same active trigger and none triggered_now.
    assert_eq!(app.pending_alpha_paper_settlements.len(), 1);
}

#[test]
fn settlement_uses_aligned_window_end() {
    // Signal at 06:34:39 in the 06:30-06:40 window.
    assert_eq!(sample.settle_due_ts, timestamp("06:40:00"));
}
```

Also assert each child trigger preserves its own entry price and opposite directions both remain pending.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test app::tests::paper -- --nocapture
```

Expected: winner-only registration produces one row and settlement remains signal time plus 600 seconds.

**Step 3: Replace winner-only Paper registration**

Iterate `decision.alpha_triggered_now`, filter `stage == AlphaRuleStage::Paper`, and construct an `AlphaDecision` for that exact candidate. Reuse the existing liquidity confirmation and plan construction path on a one-candidate slice. Register every valid trigger independently.

Live selection may still choose one execution candidate. It must not remove Paper/Research child triggers from `alpha_window_event`.

Change identity and settlement fields:

```rust
signal_id = trigger.trigger_id.clone();
settle_due_ts = decision
    .alpha_window_event
    .as_ref()
    .map(|event| event.window_end_ms)
    .unwrap_or_else(|| aligned_window_end(signal_ts));
```

Remove the global “same label and direction is already active” rule. Duplicate prevention is now the stable trigger ID `(symbol, window_start, rule, direction)`, so a rule may legitimately trigger in the next window even if an older settlement is delayed.

Keep settlement-kernel registration and legacy pending persistence aligned to the same fixed boundary.

**Step 4: Run focused tests to verify GREEN**

Run:

```bash
cargo test app::tests::paper -- --nocapture
cargo test paper_settlement -- --nocapture
```

Expected: all Paper tests pass, including multi-rule and boundary settlement.

**Step 5: Commit**

```bash
git add src/app/paper.rs src/app/paper_settlement.rs src/app/tests/paper.rs
git commit -m "feat: register all alpha window triggers"
```

### Task 4: Evolve the liquidity tape into a parent event with child triggers

**Files:**
- Modify: `src/app/alpha_event_tape.rs`
- Modify: `src/app/alpha_event_tape/event.rs`
- Modify: `src/app/alpha_event_tape/point.rs`
- Modify: `src/app/alpha_event_tape/csv.rs`
- Modify: `src/app/alpha_event_tape/shadow_queue.rs`

**Step 1: Write the failing tape tests**

Add tests in `src/app/alpha_event_tape.rs` proving:

- two rules in one window produce one parent `event_id` and two child trigger rows;
- a repeated first rule match does not create another child;
- the event end is the aligned `window_end_ms`;
- path rows include both child raw states;
- schema mismatch rotates the old CSV rather than appending incompatible rows;
- MFE/MAE is calculated from each child's own trigger time and price.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test app::alpha_event_tape::tests -- --nocapture
```

Expected: tests fail because the tape owns one full event per signal timestamp.

**Step 3: Implement parent/child tape persistence**

Replace `active_events: Vec<AlphaLiquidityEvent>` with parent window events keyed by `event_id`. The parent stores the shared points once; each child stores trigger metadata and per-trigger path statistics.

Replace `on_alpha_signal` with:

```rust
pub(super) fn observe_alpha_window(
    &mut self,
    decision: &MarketDecision,
)
```

The method:

1. upserts the parent from `decision.alpha_window_event`;
2. appends one trigger row for each `decision.alpha_triggered_now`;
3. records current raw match/blockers for every active child;
4. updates per-child MFE/MAE;
5. flushes at `window_end_ms`.

Use three append-only schemas:

- parent event summary;
- child trigger rows;
- shared path rows with serialized child raw states.

Use the existing CSV writer's rotate-on-header-mismatch policy for every changed schema. Do not silently append new columns to old headers.

Align shadow queue end times to the parent `window_end_ms`.

**Step 4: Run tape tests to verify GREEN**

Run:

```bash
cargo test app::alpha_event_tape::tests -- --nocapture
```

Expected: all parent/child tape, path, boundary, and schema rotation tests pass.

**Step 5: Commit**

```bash
git add src/app/alpha_event_tape.rs src/app/alpha_event_tape/event.rs src/app/alpha_event_tape/point.rs src/app/alpha_event_tape/csv.rs src/app/alpha_event_tape/shadow_queue.rs
git commit -m "feat: persist shared alpha window paths"
```

### Task 5: Persist active trigger identity across restart

**Files:**
- Modify: `src/config.rs`
- Modify: `src/config/defaults.rs`
- Modify: `src/app/bootstrap.rs`
- Modify: `src/alpha/window_event.rs`
- Test: `src/app/tests/bootstrap.rs`
- Test: `src/alpha/window_event.rs`

**Step 1: Write the failing restart tests**

Persist a tracker snapshot containing an unexpired trigger, restore it, and assert:

```rust
let restored = AlphaWindowEventTracker::load(&path, now_ms)?;
let next = restored.observe("BTCUSDT", now_ms + 1_000, 101.0, &[matched(MsrRevLong, Long)]);
assert!(next.unwrap().triggered_now.is_empty());
```

Also assert expired windows are not restored as active and malformed state returns a warning/error without corrupting the source file.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test window_event::tests::restart -- --nocapture
cargo test app::tests::bootstrap -- --nocapture
```

Expected: tests fail because the tracker is memory-only.

**Step 3: Add atomic tracker persistence**

Add a configurable pending-state path under the existing runtime/paper artifact area. Serialize after inserting new triggers and after path-state updates. Write to a sibling temporary file and atomically rename it into place.

During bootstrap:

- load only events whose `window_end_ms > now_ms`;
- restore trigger IDs before scans start;
- reconcile expired Paper settlements through the existing settlement kernel;
- never turn a stale or malformed file into a new trigger silently.

**Step 4: Run restart tests to verify GREEN**

Run:

```bash
cargo test window_event::tests::restart -- --nocapture
cargo test app::tests::bootstrap -- --nocapture
```

Expected: restart identity and expiry tests pass.

**Step 5: Commit**

```bash
git add src/config.rs src/config/defaults.rs src/app/bootstrap.rs src/alpha/window_event.rs src/app/tests/bootstrap.rs
git commit -m "feat: restore active alpha window triggers"
```

### Task 6: Remove duplicate cooldown semantics and expose clear lifecycle labels

**Files:**
- Modify: `src/app/alpha_context_samples.rs`
- Modify: `src/app/display.rs`
- Modify: `src/alert/telegram.rs`
- Test: `src/app/tests/alpha_context_samples.rs`
- Test: `src/app/tests/display.rs`

**Step 1: Write the failing tests**

Add tests asserting:

- context samples use the durable trigger ID instead of a 600-second MSR-only cooldown;
- display distinguishes `RAW MATCH`, `TRIGGERED NOW`, and `ACTIVE EVENT`;
- `Confluence` and `Conflict` show all involved rule labels;
- Paper triggers are not labeled as Live execution.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test alpha_context_samples -- --nocapture
cargo test app::tests::display -- --nocapture
```

Expected: old cooldown and winner-oriented labels fail the new expectations.

**Step 3: Implement lifecycle-aware consumers**

Remove `has_pending_registration_cooldown` as the source of event identity. Register context samples only for `alpha_triggered_now`, keyed by the durable trigger ID.

Update operational text without changing strategy ranking:

```text
RAW MATCH      instantaneous predicate
TRIGGERED NOW  first rule occurrence in this aligned window
ACTIVE EVENT   durable child trigger still collecting path
CONFLUENCE     two or more same-direction child triggers
CONFLICT       child triggers include both directions
```

**Step 4: Run focused tests to verify GREEN**

Run:

```bash
cargo test alpha_context_samples -- --nocapture
cargo test app::tests::display -- --nocapture
```

Expected: lifecycle labels and context sample identity tests pass.

**Step 5: Commit**

```bash
git add src/app/alpha_context_samples.rs src/app/display.rs src/alert/telegram.rs src/app/tests/alpha_context_samples.rs src/app/tests/display.rs
git commit -m "feat: expose alpha event lifecycle semantics"
```

### Task 7: Full regression verification

**Files:**
- Modify only files required by failures caused by this feature.

**Step 1: Format**

Run:

```bash
cargo fmt --check
```

Expected: exit code 0.

If formatting is needed, run `cargo fmt`, inspect the diff, then rerun `cargo fmt --check`.

**Step 2: Run focused strategy tests**

Run:

```bash
cargo test --test alpha -- --nocapture
cargo test app::alpha_event_tape::tests -- --nocapture
cargo test app::tests::paper -- --nocapture
```

Expected: all focused tests pass.

**Step 3: Run the full suite**

Run:

```bash
cargo test
```

Expected: exit code 0 with no failed tests.

**Step 4: Inspect the final diff**

Run:

```bash
git status --short
git diff --check
git diff --stat
```

Expected: only intended Alpha lifecycle, Paper, tape, display, tests, config, and plan files are changed; pre-existing `output/` and `tmp/` remain untouched.

**Step 5: Commit**

```bash
git add <only intended files>
git commit -m "test: verify alpha window lifecycle"
```
