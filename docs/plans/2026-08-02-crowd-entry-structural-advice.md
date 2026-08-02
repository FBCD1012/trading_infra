# Crowd Entry Structural Advice Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a frozen, research-only UP/DOWN structural probability and follow/fade recommendation to the isolated Crowd Entry command, with dedicated registration and ten-minute settlement files.

**Architecture:** A pure `crowd_entry::advice` module owns all calculation and terminology. Runtime invokes it exactly once on `ForecastBookUpdate::Registered`, passes the immutable value to display and the existing settlement task, and appends it through a dedicated idempotent recorder. The existing Crowd Entry settlement adapter writes a second advice-only outcome CSV while preserving the old forecast and settlement CSV schemas and accepting legacy payloads without advice.

**Tech Stack:** Rust, serde, existing CSV helpers, existing SQLite settlement kernel, Tokio process integration tests.

---

### Task 1: Pure Structural Advice Estimator

**Files:**
- Create: `src/crowd_entry/advice.rs`
- Modify: `src/crowd_entry/mod.rs`

**Step 1: Write failing estimator tests**

Add unit tests that build `ForecastDraft` and `ZoneFeaturesV1` fixtures and assert:

- long crowd plus bullish response returns `FOLLOW_UP`;
- short crowd plus bearish response returns `FOLLOW_DOWN`;
- long crowd plus bearish response returns `FADE_DOWN`;
- short crowd plus bullish response returns `FADE_UP`;
- weak response within 43%-57% returns `OBSERVE` with no recommended direction;
- missing OI reduces quality by `0.10` and moves probability toward 50%;
- unavailable depth removes the `0.20` quality increment;
- output is bounded to 20%-80%;
- long 90/short 25, full bullish response, complete depth, missing OI produces UP 71.9375%.

**Step 2: Run the focused test and verify RED**

Run: `cargo test crowd_entry::advice::tests --lib`

Expected: compilation failure because `crowd_entry::advice` does not exist.

**Step 3: Implement the immutable estimator**

Create:

- `ADVICE_VERSION = "crowd_entry_structural_advice.v1"`;
- `AdviceAction::{FollowUp, FollowDown, FadeUp, FadeDown, Observe}`;
- `EventContractDirection::{Up, Down}`;
- `StructuralAdviceV1` with forecast identity, frozen timestamps, crowd direction/strength, response components, quality, UP/DOWN probability, calibration flag, action, optional direction, reason codes, and missing-data codes;
- `estimate_structural_advice(draft, features)` implementing the approved formula;
- serialization names and stable `as_str()` methods for CSV persistence.

Keep the existing 1bp and 5% thresholds in one named location. Reject non-registered/invalid inputs with `anyhow::ensure` rather than producing NaN.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test crowd_entry::advice::tests --lib`

Expected: all estimator tests pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/advice.rs src/crowd_entry/mod.rs
git commit -m "feat: add crowd entry structural advice estimator"
```

### Task 2: Dedicated Advice Registration Recorder

**Files:**
- Create: `src/crowd_entry/advice_recorder.rs`
- Modify: `src/crowd_entry/mod.rs`
- Modify: `src/crowd_entry/recorder.rs`

**Step 1: Write failing recorder tests**

Assert that:

- opening creates `advice_v1.csv` with one stable header;
- appending the same forecast twice writes one row;
- reopening reloads delivered forecast IDs;
- all formula inputs and outputs are present;
- `CrowdEntryOutputLayout` owns `advice_v1.csv` and `advice_settlements_v1.csv` and rejects overlaps with configured runtime paths.

**Step 2: Run tests and verify RED**

Run: `cargo test crowd_entry::advice_recorder::tests crowd_entry::recorder::tests --lib`

Expected: missing recorder/layout fields.

**Step 3: Implement the recorder and layout**

Add an append-only `AdviceRecorder` using `CsvHeaderPolicy::RotateTimestampedLegacyExtensionOnMismatch`. Key idempotency by `forecast_id`. Add the two dedicated file paths to `CrowdEntryOutputLayout` and its isolation comparison set. Do not alter `FORECAST_CSV_HEADER` or the old settlement header.

**Step 4: Run tests and verify GREEN**

Run: `cargo test crowd_entry::advice_recorder::tests crowd_entry::recorder::tests --lib`

Expected: all pass.

**Step 5: Commit**

```bash
git add src/crowd_entry/advice_recorder.rs src/crowd_entry/mod.rs src/crowd_entry/recorder.rs
git commit -m "feat: persist isolated crowd entry advice"
```

### Task 3: Advice-Aware Fixed Ten-Minute Settlement

**Files:**
- Modify: `src/crowd_entry/settlement.rs`

**Step 1: Write failing settlement tests**

Assert that:

- a new task payload contains the exact frozen advice;
- resolving a timely UP event marks UP advice correct and calculates `(p_up - 1)^2`;
- resolving a timely DOWN event calculates `(p_up - 0)^2`;
- `OBSERVE` has no correctness result but retains the probability diagnostic;
- late evidence has neither correctness nor squared error;
- legacy payload JSON without advice still deserializes and settles normally;
- delivery appends one row to `advice_settlements_v1.csv` and is idempotent across restart.

**Step 2: Run settlement tests and verify RED**

Run: `cargo test crowd_entry::settlement::tests --lib`

Expected: payload/result and adapter do not yet support advice.

**Step 3: Extend the settlement payload compatibly**

- Add `advice: Option<StructuralAdviceV1>` with `#[serde(default)]` to payload and result.
- Pass advice into `task_draft` and `CrowdEntrySettlementRuntime::register`.
- Continue accepting legacy payload version `crowd_entry_forecast_payload.v1`; write new tasks as `crowd_entry_forecast_payload.v2`.
- Keep the existing adapter key compatible with pending tasks.
- Open the dedicated advice-settlement recorder alongside the existing settlement adapter.
- Write timely outcome, optional correctness, and optional squared error to `advice_settlements_v1.csv`.
- Preserve the existing `SETTLEMENT_CSV_HEADER` byte-for-byte.

**Step 4: Run settlement tests and verify GREEN**

Run: `cargo test crowd_entry::settlement::tests --lib`

Expected: all pass, including legacy compatibility.

**Step 5: Commit**

```bash
git add src/crowd_entry/settlement.rs
git commit -m "feat: settle frozen crowd entry advice"
```

### Task 4: Runtime Freeze And Terminal Advice Block

**Files:**
- Modify: `src/crowd_entry/runtime.rs`
- Modify: `src/crowd_entry/display.rs`
- Modify: `tests/crowd_entry_forecast_process.rs`

**Step 1: Write failing display/runtime tests**

Assert that the first registration block contains:

- `研究建议` with UP/DOWN and follow/fade wording;
- `结构概率` with both sides;
- the uncalibrated label;
- trigger evidence and data-shrink reason;
- frozen recommendation/probability state.

Assert reversal output does not show a recomputed recommendation and explicitly says the original advice remains frozen. Update the process test to require exactly the two new Crowd Entry-owned output filenames and to reject probability/model claims outside the approved wording.

**Step 2: Run tests and verify RED**

Run:

```bash
cargo test crowd_entry::display::tests --lib
cargo test --test crowd_entry_forecast_process
```

Expected: advice is absent from display and output layout.

**Step 3: Wire the one-time runtime flow**

On `ForecastBookUpdate::Registered` only:

1. compute `StructuralAdviceV1` from the registered draft and current frozen feature snapshot;
2. register the existing ten-minute settlement task with that advice;
3. append the unchanged forecast row;
4. append the dedicated advice row;
5. print the registration block with the advice.

Do not call the estimator in `PathUpdated`, `Conflict`, display helpers, or settlement resolution. Path updates only print that the first advice remains frozen.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test crowd_entry::display::tests --lib
cargo test crowd_entry::runtime::tests --lib
cargo test --test crowd_entry_forecast_process
```

Expected: all pass; process exits on the first SIGINT and creates only five Crowd Entry-owned files.

**Step 5: Commit**

```bash
git add src/crowd_entry/runtime.rs src/crowd_entry/display.rs tests/crowd_entry_forecast_process.rs
git commit -m "feat: freeze crowd entry advice at registration"
```

### Task 5: Verification And Main-Branch Integration

**Files:**
- Modify only if verification exposes a defect.

**Step 1: Run formatting**

Run: `cargo fmt --check`

Expected: exit 0.

**Step 2: Run all tests**

Run: `cargo test`

Expected: all tests pass; existing ignored tests remain ignored.

**Step 3: Build the standalone release binary**

Run: `cargo build --release`

Expected: optimized binary builds successfully without starting any service.

**Step 4: Verify isolation and diff**

Run:

```bash
git status --short
git diff HEAD~4 --stat
rg -n "StructuralAdvice|advice_v1|advice_settlements_v1" src/crowd_entry tests/crowd_entry_forecast_process.rs
```

Expected: only Crowd Entry modules, its process test, and design/plan docs changed; no Alpha registration, shared strategy behavior, config promotion, or startup script changes.

**Step 5: Integrate safely**

Fetch `origin/main`, update the clean integration worktree, cherry-pick the feature commits, rerun full tests there, push `main` without force, and verify the remote SHA with `git ls-remote`. Do not modify the dirty primary workspace or running processes.
