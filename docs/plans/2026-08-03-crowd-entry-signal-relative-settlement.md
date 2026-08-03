# Crowd Entry Signal-Relative Settlement Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make only the isolated Crowd Entry crowding strategy freeze at its first valid signal and settle against that trigger price exactly 600 seconds later.

**Architecture:** Add a Crowd Entry-owned signal-horizon primitive and an explicit single-active-contract state in the Crowd Entry runtime. Keep shared wall-clock helpers unchanged, build and settle Monte Carlo against the frozen signal price, restore the active payload from the isolated SQLite database, and route all new records to signal-relative Crowd Entry-only files so old wall-clock samples remain untouched.

**Tech Stack:** Rust, Tokio, serde, CSV append/rotation, SQLite settlement kernel, existing Crowd Entry contract/Monte Carlo/path modules.

---

## Engineering Constraints

- Work only in `/private/tmp/trading-system-crowd-path-monte-carlo` on branch
  `codex/crowd-path-monte-carlo`.
- Follow @superpowers:test-driven-development for every behavior change.
- Follow @trading-system-engineering for terminology, runtime ownership, output
  isolation, and verification.
- Do not start, stop, signal, or rebuild any user-running service.
- Do not modify `src/liquidity/*`, Alpha, Binance ten-minute pricing,
  Polymarket, probability strategies, shared settlement semantics, or startup
  scripts.
- Do not change `crowd_entry::forecast::window_start_ms` or
  `window_target_ms`; they remain legacy wall-clock helpers.
- Preserve one frozen Monte Carlo estimate, two-axis path classification,
  readiness gates, and first-post-boundary aggregate-trade settlement.
- Preserve old Crowd Entry files and SQLite data under their existing names.

### Task 1: Add a Crowd Entry-owned signal horizon

**Files:**

- Create: `src/crowd_entry/horizon.rs`
- Modify: `src/crowd_entry/mod.rs`
- Test: `src/crowd_entry/horizon.rs`

**Step 1: Write failing horizon tests**

Add tests requiring an arbitrary signal to receive a full 600-second horizon,
a boundary signal to receive the same duration, and overflow to fail:

```rust
#[test]
fn arbitrary_signal_gets_a_full_ten_minute_horizon() {
    let horizon = SignalHorizonV1::from_signal(1_623_456).unwrap();
    assert_eq!(horizon.signal_ts_ms, 1_623_456);
    assert_eq!(horizon.target_ts_ms, 2_223_456);
    assert_eq!(horizon.duration_ms(), 600_000);
}

#[test]
fn wall_clock_boundary_does_not_shorten_the_horizon() {
    let horizon = SignalHorizonV1::from_signal(1_800_000).unwrap();
    assert_eq!(horizon.target_ts_ms, 2_400_000);
}

#[test]
fn invalid_or_overflowing_signal_is_rejected() {
    assert!(SignalHorizonV1::from_signal(-1).is_err());
    assert!(SignalHorizonV1::from_signal(i64::MAX).is_err());
}
```

**Step 2: Run tests and verify RED**

Run:

```bash
cargo test --lib crowd_entry::horizon::tests -- --nocapture
```

Expected: compilation fails because `crowd_entry::horizon` does not exist.

**Step 3: Implement the minimal primitive**

Use a Crowd Entry-only protocol constant and checked arithmetic:

```rust
pub const SIGNAL_RELATIVE_HORIZON_MS: i64 = 600_000;
pub const SIGNAL_RELATIVE_HORIZON_PROTOCOL: &str =
    "crowd_entry_signal_plus_600s_first_post_boundary_trade.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SignalHorizonV1 {
    pub signal_ts_ms: i64,
    pub target_ts_ms: i64,
}

impl SignalHorizonV1 {
    pub fn from_signal(signal_ts_ms: i64) -> anyhow::Result<Self> {
        anyhow::ensure!(signal_ts_ms >= 0, "Crowd Entry signal timestamp is negative");
        let target_ts_ms = signal_ts_ms
            .checked_add(SIGNAL_RELATIVE_HORIZON_MS)
            .ok_or_else(|| anyhow::anyhow!("Crowd Entry signal horizon overflow"))?;
        Ok(Self { signal_ts_ms, target_ts_ms })
    }

    pub const fn duration_ms(self) -> i64 {
        self.target_ts_ms - self.signal_ts_ms
    }

    pub fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.target_ts_ms.checked_sub(self.signal_ts_ms)
                == Some(SIGNAL_RELATIVE_HORIZON_MS),
            "Crowd Entry horizon is not exactly 600 seconds"
        );
        Ok(())
    }
}
```

Export only from `src/crowd_entry/mod.rs`. Do not edit the wall-clock helpers.

**Step 4: Run tests and verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/horizon.rs src/crowd_entry/mod.rs
git commit -m "feat: define Crowd Entry signal horizon"
```

### Task 2: Make contract identity signal-relative

**Files:**

- Modify: `src/crowd_entry/contract.rs`
- Test: `src/crowd_entry/contract.rs`

**Step 1: Write failing identity tests**

Add one test constructing candidates with `signal_ts_ms = 1_623_456`,
`window_start_ms = 1_623_456`, and `target_ts_ms = 2_223_456` and assert:

```rust
assert_eq!(registered.signal_ts_ms, 1_623_456);
assert_eq!(registered.window_start_ms, registered.signal_ts_ms);
assert_eq!(registered.target_ts_ms - registered.signal_ts_ms, 600_000);
assert_eq!(
    registered.contract_id.as_str(),
    "crowd-entry-signal-10m:v1:1623456:2223456"
);
assert_eq!(
    registered.forecast_id.as_str(),
    "crowd-entry-contract-v3:1623456:2223456"
);
```

Also add a test that a candidate batch with a target other than signal plus
600 seconds is rejected.

**Step 2: Run focused tests and verify RED**

```bash
cargo test --lib crowd_entry::contract::tests -- --nocapture
```

Expected: identity assertions fail with the old `btc-10m` and `v2` strings;
the invalid horizon is currently accepted.

**Step 3: Implement minimal identity validation**

- Validate the first candidate with `SignalHorizonV1`.
- Require `window_start_ms == signal_ts_ms` for first registration.
- Require every first-snapshot candidate to share the exact signal-relative
  start and target.
- Change only Crowd Entry contract identity strings to the values in the test.
- Keep later path candidates allowed to carry later observation timestamps
  while retaining the frozen contract start and target.

Do not change shared settlement IDs or other lane namespaces.

**Step 4: Run tests and verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/contract.rs
git commit -m "feat: anchor Crowd Entry identity to its signal"
```

### Task 3: Add the single-active-contract runtime state

**Files:**

- Modify: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/runtime.rs`

**Step 1: Write failing state tests**

Introduce a narrow runtime-owned structure in the test API:

```rust
#[test]
fn first_registration_arms_one_signal_relative_contract() {
    let mut state = ActiveCrowdContractState::default();
    let active = active_contract("contract-a", 1_623_456, 2_223_456);
    assert!(state.arm(active.clone()).unwrap());
    assert_eq!(state.current(), Some(&active));
}

#[test]
fn later_signals_reuse_the_active_horizon_without_rearming() {
    let mut state = ActiveCrowdContractState::default();
    state.arm(active_contract("contract-a", 1_623_456, 2_223_456)).unwrap();
    assert_eq!(
        state.candidate_horizon(1_700_000).unwrap(),
        SignalHorizonV1 { signal_ts_ms: 1_623_456, target_ts_ms: 2_223_456 }
    );
    assert_eq!(state.arm_count(), 1);
}

#[test]
fn only_matching_terminal_result_rearms_the_engine() {
    let mut state = ActiveCrowdContractState::default();
    state.arm(active_contract("contract-a", 1_623_456, 2_223_456)).unwrap();
    assert!(!state.release("contract-b"));
    assert!(state.release("contract-a"));
    assert!(state.current().is_none());
}
```

Add a runtime-level regression test with a simulation-call counter: process a
first eligible snapshot, then a later eligible snapshot before target, and
assert one registration and one Monte Carlo invocation while later path
evidence is still accepted.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::runtime::tests -- --nocapture
```

Expected: compilation fails because the active-contract state does not exist.

**Step 3: Implement the minimal state engine**

Add runtime-owned data structures, not a model:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveCrowdContractV1 {
    contract_id: String,
    horizon: SignalHorizonV1,
}

#[derive(Debug, Default)]
struct ActiveCrowdContractState {
    current: Option<ActiveCrowdContractV1>,
}
```

Runtime behavior:

1. With no active contract, candidate start is the snapshot signal timestamp
   and target is checked `signal + 600_000`.
2. After `ContractBookUpdate::Registered`, arm the state using the frozen
   contract identity and horizon.
3. While active, build later candidate batches with the active start/target so
   `ContractBook` treats them as resonance/conflict paths and never calls the
   Monte Carlo closure again.
4. On an acknowledged Crowd Entry Monte Carlo result with the matching
   contract ID, release the state.
5. If `now > target + max_settlement_lag_ms` and no terminal result exists,
   release the in-memory state as expired without manufacturing a settlement.

Replace wall-clock `current_window_start_ms` routing only inside Crowd Entry
runtime. Do not edit shared window functions.

**Step 4: Run tests and verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs
git commit -m "feat: keep one active Crowd Entry contract"
```

### Task 4: Build Monte Carlo against the frozen trigger price

**Files:**

- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/monte_carlo.rs`
- Test: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/monte_carlo.rs`

**Step 1: Write failing baseline tests**

Add a runtime observation test where liquidity `window_open = 99_000` and the
Crowd Entry signal price is `100_000`:

```rust
assert_eq!(observation.signal_price, 100_000.0);
assert_eq!(observation.window_open_price, 100_000.0);
assert_eq!(observation.target_ts_ms - observation.observed_at_ms, 600_000);
```

Add a Monte Carlo classification test where the terminal price is above the
old wall-clock open but below the trigger price; the path must be DOWN, not UP.
Use deterministic inputs or the existing terminal-classification helper rather
than relying on random chance.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::runtime::tests -- --nocapture
cargo test --lib crowd_entry::monte_carlo::tests -- --nocapture
```

Expected: the observation still contains liquidity `window_open`, and the old
baseline test reports UP.

**Step 3: Implement minimal baseline change**

In Crowd Entry `monte_carlo_observation`, set both the simulation baseline and
signal price to the frozen contract entry price. Keep the serialized legacy
field `window_open_price` for backward-compatible internal structure, but its
value for the new signal-relative protocol must equal `signal_price`.

Add validation before simulation:

```rust
ensure!(
    input.window_open_price == input.signal_price,
    "signal-relative Crowd Entry baseline changed"
);
```

Do not modify Monte Carlo probability formulas beyond using the approved
baseline.

**Step 4: Run tests and verify GREEN**

Run both commands from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/monte_carlo.rs
git commit -m "fix: simulate Crowd Entry from its trigger price"
```

### Task 5: Version and enforce signal-relative settlement payloads

**Files:**

- Modify: `src/crowd_entry/settlement.rs`
- Test: `src/crowd_entry/settlement.rs`

**Step 1: Write failing settlement tests**

Cover these exact behaviors:

```rust
#[test]
fn monte_carlo_task_targets_signal_plus_six_hundred_seconds() {
    let contract = signal_relative_contract(1_623_456, 100_000.0);
    let task = monte_carlo_task_draft(&contract, 5_000).unwrap();
    assert_eq!(task.target_ts_ms, 2_223_456);
    assert_eq!(task.payload_version, "crowd_entry_monte_carlo_payload.v2");
    assert_eq!(task.adapter_version, "crowd_entry_monte_carlo_adapter.v4");
}

#[test]
fn settlement_direction_compares_with_trigger_price() {
    let payload = signal_relative_payload(100_000.0);
    let result = resolve_crowd_entry_monte_carlo_payload(
        &payload,
        &evidence_at(payload.target_ts_ms, 99_900.0),
    ).unwrap();
    assert_eq!(result.event_direction.as_deref(), Some("down"));
}

#[test]
fn old_wall_clock_payload_is_not_restored_as_signal_relative() {
    let payload = legacy_wall_clock_payload();
    assert!(validate_signal_relative_payload(&payload).is_err());
}
```

Also test equality remains flat and late evidence remains invalid.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::settlement::tests -- --nocapture
```

Expected: old adapter/payload versions remain; legacy wall-clock target is
accepted; direction uses `window_open_price`.

**Step 3: Implement minimal payload enforcement**

- Bump only Crowd Entry Monte Carlo adapter/payload/result protocol versions as
  needed for the new semantics.
- Add `horizon_protocol` to `CrowdEntryMonteCarloSettlementPayload` with strict
  validation against `SIGNAL_RELATIVE_HORIZON_PROTOCOL`.
- Require `window_start_ms == signal_ts_ms`.
- Require `target_ts_ms == signal_ts_ms + 600_000` using checked arithmetic.
- Require `window_open_price == signal_price` for the new payload.
- Resolve event direction against `payload.signal_price` explicitly.
- Apply the same validation in `pending_payloads()` before restart restoration.

Do not change other Crowd Entry legacy adapters or any other settlement lane.

**Step 4: Run tests and verify GREEN**

Run the command from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/settlement.rs
git commit -m "fix: enforce signal-relative Crowd Entry settlement"
```

### Task 6: Restore and rearm the exact active contract

**Files:**

- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/settlement.rs`
- Test: `src/crowd_entry/runtime.rs`
- Test: `src/crowd_entry/settlement.rs`

**Step 1: Write failing restart tests**

Extend the existing pending-payload reopen test to use an unaligned signal
timestamp and assert exact identity, baseline, target, seed, and path geometry.

Add runtime tests:

```rust
#[test]
fn restored_pending_payload_arms_the_same_contract_once() {
    // Restore one valid v2 payload, then assert active state and path display
    // contain the same contract and no Monte Carlo call occurred.
}

#[test]
fn expired_payload_does_not_rearm_runtime() {
    // A payload whose target + max lag is behind now is not active.
}

#[test]
fn acknowledged_result_rearms_for_the_next_signal() {
    // Release contract A, then assert a later valid signal gets its own T0+600s.
}
```

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::settlement::tests -- --nocapture
cargo test --lib crowd_entry::runtime::tests -- --nocapture
```

Expected: restored paths do not arm the new active state and terminal results do
not rearm it.

**Step 3: Implement restoration and release**

- Restore at most one non-expired, strictly validated signal-relative payload.
- Arm `ActiveCrowdContractState` before processing the bootstrap snapshot.
- Register frozen path geometry without printing a second freeze card.
- During restored activity, observe paths and skip simulation/registration.
- Release only a matching acknowledged result or explicit lag expiry.
- Never reconstruct mutable strategy candidates from CSV.

**Step 4: Run tests and verify GREEN**

Run both commands from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/settlement.rs
git commit -m "fix: restore signal-relative Crowd Entry lifecycle"
```

### Task 7: Isolate new samples and correct terminal wording

**Files:**

- Modify: `src/crowd_entry/recorder.rs`
- Modify: `src/crowd_entry/display.rs`
- Test: `src/crowd_entry/recorder.rs`
- Test: `src/crowd_entry/display.rs`

**Step 1: Write failing output tests**

Require new Crowd Entry-only paths that do not overlap old wall-clock files:

```rust
assert_eq!(layout.forecasts_csv.file_name().unwrap(), "signal_forecasts_v1.csv");
assert_eq!(layout.monte_carlo_probabilities_csv.file_name().unwrap(), "signal_monte_carlo_probabilities_v1.csv");
assert_eq!(layout.monte_carlo_settlements_csv.file_name().unwrap(), "signal_monte_carlo_settlements_v1.csv");
assert_eq!(layout.settlement_database.file_name().unwrap(), "signal_settlement_control_v1.sqlite3");
```

Use the `signal_` prefix consistently for every Crowd Entry file owned by the
layout, including audit and path files, so one run cannot mix protocols.

Require the frozen card to contain:

```text
│ 触发基准       价格 100000.00
│ 观察周期       触发后完整十分钟
│ 固定结算       00:37:03 · T0+600秒
```

Require it not to contain `本轮开盘`, `十分钟边界`, or wording that implies a
wall-clock bucket.

**Step 2: Run tests and verify RED**

```bash
cargo test --lib crowd_entry::recorder::tests -- --nocapture
cargo test --lib crowd_entry::display::tests -- --nocapture
```

Expected: old file names and wall-clock wording remain.

**Step 3: Implement isolated paths and wording**

- Change only `CrowdEntryOutputLayout` file names to the approved `signal_`
  namespace.
- Preserve the old files; do not rename, delete, archive, or append to them.
- Update only Crowd Entry display strings and cards.
- Keep the raw CSV values exact and append-safe.

**Step 4: Run tests and verify GREEN**

Run both commands from Step 2. Expected: PASS.

**Step 5: Commit**

```bash
git add src/crowd_entry/recorder.rs src/crowd_entry/display.rs
git commit -m "fix: isolate signal-relative Crowd Entry records"
```

### Task 8: Verify isolation and full regression

**Files:**

- Modify only if a verification failure reveals an in-scope Crowd Entry defect.

**Step 1: Run all Crowd Entry library tests**

```bash
cargo test --lib crowd_entry -- --nocapture
```

Expected: PASS. If socket-binding client tests are denied by the sandbox, rerun
the same command with approved local-socket permissions; do not weaken tests.

**Step 2: Verify CLI availability without connecting**

```bash
cargo run --quiet -- crowd-entry-forecast --help
```

Expected: exit 0 and show `--config`, `--liquidity-url`, and `--output-dir`.

**Step 3: Verify formatting and compilation**

```bash
cargo fmt --all -- --check
cargo check --all-targets
```

Expected: both exit 0 without warnings caused by this change.

**Step 4: Run the complete suite**

```bash
cargo test
```

Expected: PASS. Socket tests may require the same approved local-socket
permission used by the existing baseline.

**Step 5: Inspect scope**

Use the design commit as the base:

```bash
git diff --check 1b12fef..HEAD
git diff --stat 1b12fef..HEAD
git diff --name-only 1b12fef..HEAD
git diff 1b12fef..HEAD -- src/liquidity src/alpha src/app scripts config.yaml
```

Expected:

- no whitespace errors;
- implementation files are limited to `src/crowd_entry/*` and its tests;
- the explicit non-Crowd-Entry diff is empty.

**Step 6: Commit verification-only fixes if required**

If no fix is required, do not create an empty commit. If an in-scope fix is
required:

```bash
git add <exact-crowd-entry-files>
git commit -m "test: complete Crowd Entry signal horizon verification"
```
