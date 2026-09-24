# Shock OOS Quality View Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve every raw Shock/FailedRetest fact while producing one deterministic training-selection manifest and honest, same-grain CLI progress.

**Architecture:** Add the derived classification and manifest contract to `trading-research::shock_oos_quality`, outside the protocol-bound `failed_retest_oos.rs`. The live binary rebuilds the manifest atomically from append-only ledgers and uses the same classification result for CLI counts, so training eligibility and operator display cannot drift apart.

**Tech Stack:** Rust, Serde, existing `trading_infra::storage::atomic_json`, append-only JSONL ledgers, Cargo tests.

---

### Task 1: Define mutually exclusive training dispositions

**Files:**
- Modify: `crates/trading-research/src/shock_oos_quality.rs`

**Step 1: Write failing tests**

Add tests showing that:

- a settled `QUALIFIED_JOINT` checkpoint is `SETTLED_JOINT`;
- a settled `TRADE_BASELINE_ONLY` checkpoint is `SETTLED_TRADE_ONLY`;
- `SETTLEMENT_DEADLINE_MISSED` and checkpoint-level `SUPERVISOR_QUALITY_INTERRUPTED` are `UNAVAILABLE`;
- a non-terminal checkpoint is `PENDING`;
- a missing/conflicting quality decision is rejected or `QUARANTINED`;
- the state counts sum exactly to the number of unique checkpoint IDs.

**Step 2: Verify RED**

Run:

```bash
cargo test -p trading-research shock_oos_quality::tests::training_selection -- --nocapture
```

Expected: FAIL because the disposition and selection APIs do not exist.

**Step 3: Implement the minimal contract**

Add:

```rust
pub const TRAINING_SELECTION_PROTOCOL: &str = "shock_oos_training_selection.v1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TrainingDisposition {
    SettledJoint,
    SettledTradeOnly,
    Unavailable,
    Pending,
    Quarantined,
}
```

Add a deterministic builder accepting episodes, checkpoints, settlements, rejections, quality decisions, the frozen identity fields, and `generated_at_ms`. Validate unique IDs and references before producing records and aggregate counts. Use checkpoint-specific rejection identity matching; do not classify an episode-wide termination as a checkpoint settlement failure unless its stable rejection ID names that checkpoint.

**Step 4: Verify GREEN**

Run the focused test command and expect PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/shock_oos_quality.rs
git commit -m "feat: classify shock OOS training eligibility"
```

### Task 2: Persist the immutable-source training selection manifest

**Files:**
- Modify: `crates/trading-research/src/shock_oos_quality.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Write failing tests**

Add tests proving that the manifest:

- contains only settled joint checkpoint IDs in `joint_checkpoint_ids`;
- deduplicates those IDs to joint episode IDs;
- reports the non-overlapping ten-minute episode count;
- binds thresholds SHA, source candidate SHA and build SHA;
- rebuilds deterministically from the same ledgers;
- excludes supervisor-interrupted checkpoints from both pending and training IDs.

**Step 2: Verify RED**

Run:

```bash
cargo test -p trading-research --bin shock_candidate_oos training_selection -- --nocapture
```

Expected: FAIL because runtime persistence is not wired.

**Step 3: Implement minimal persistence**

- Expose read-only quality decisions from `ShockOosQualityLedger`.
- Retain `source_candidate_sha256` inside `FailedRetestRuntimeV1`.
- Build the selection after ledger recovery and on every V6 report update.
- Write `training_selection_v1.json` with `atomic_json::write_pretty`.
- Fail the view write atomically while leaving all JSONL ledgers untouched.

**Step 4: Verify GREEN**

Run the binary tests and expect PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/shock_oos_quality.rs crates/trading-research/src/bin/shock_candidate_oos.rs
git commit -m "feat: persist shock OOS training selection"
```

### Task 3: Make CLI progress use one honest grain

**Files:**
- Modify: `crates/trading-research/src/shock_candidate_oos.rs`
- Modify: `crates/trading-research/src/bin/shock_candidate_oos.rs`

**Step 1: Write failing tests**

Update/add display tests requiring:

```text
V6历史事件 ... episode N | checkpoint M | 独立10m K
V6实时联合 ... episode N | checkpoint M | 独立10m K | 待结算 P | 不可用 Q
```

The historical and live progress bars must both advance by settled episode count. A supervisor-interrupted checkpoint must increase unavailable/quarantined and must not increase pending.

**Step 2: Verify RED**

Run:

```bash
cargo test -p trading-research --lib shock_candidate_oos::tests::cli_progress -- --nocapture
cargo test -p trading-research --bin shock_candidate_oos failed_retest_progress -- --nocapture
```

Expected: FAIL with the old checkpoint-based live bar and old pending count.

**Step 3: Implement minimal display changes**

- Extend `FailedRetestProgressSnapshot` with historical checkpoint count and live qualified-joint episode count.
- Read historical `settlements` in addition to settled episodes and independent ten-minute episodes.
- Reuse the training selection summary for pending, unavailable, qualified checkpoint, qualified episode and independent-ten-minute counts.
- Keep V3 bars unchanged and explicitly label their existing grain.

**Step 4: Verify GREEN**

Run both focused test commands and expect PASS.

**Step 5: Commit**

```bash
git add crates/trading-research/src/shock_candidate_oos.rs crates/trading-research/src/bin/shock_candidate_oos.rs
git commit -m "fix: report shock OOS quality with consistent grain"
```

### Task 4: Verify against a copy of the current production ledgers

**Files:**
- Test: `crates/trading-research/src/bin/shock_candidate_oos.rs`
- No mutation of canonical `logs/`

**Step 1: Copy current V6 ledgers to a temporary directory**

Use a new `mktemp -d` path and copy the V6 files. Record SHA-256 for the canonical JSONL files before the test.

**Step 2: Build and run the updated binary against the copy**

Run validation/recovery against the copied output directory and generate `training_selection_v1.json`.

**Step 3: Verify the expected quality equation**

Assert:

```text
unique checkpoints
= settled joint
+ settled trade-only
+ unavailable
+ pending
+ quarantined
```

Confirm the 29 known checkpoint-level supervisor interruptions are unavailable rather than pending, and no selected joint ID belongs to a low-quality state.

**Step 4: Verify immutability**

Recalculate canonical JSONL SHA-256 values and require exact equality with the pre-test values.

**Step 5: Commit any fixture-only test changes**

```bash
git add crates/trading-research/src/bin/shock_candidate_oos.rs
git commit -m "test: audit shock OOS quality view against recovered ledgers"
```

### Task 5: Complete verification

**Files:**
- Verify only

**Step 1: Format and focused tests**

```bash
cargo fmt --all -- --check
cargo test -p trading-research --lib shock_oos_quality
cargo test -p trading-research --lib shock_candidate_oos
cargo test -p trading-research --bin shock_candidate_oos
```

Expected: all PASS.

**Step 2: Architecture and workspace checks**

```bash
cargo check --workspace --all-targets
cargo test --test architecture_boundaries
git diff --check
```

Expected: all PASS and no layer-boundary regression.

**Step 3: Release build**

```bash
cargo build --release -p trading-research --bin shock_candidate_oos
```

Expected: PASS.

**Step 4: Review final diff**

Confirm `failed_retest_oos.rs`, canonical logs, artifacts, models, thresholds and source candidates are unchanged.

