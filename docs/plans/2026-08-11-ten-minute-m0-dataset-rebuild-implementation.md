# Ten-Minute M0 Dataset Rebuild Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a deterministic two-layer M0 research dataset from the settlement SQLite database and causal pre-M0 microstructure tapes, audit its quality, and retrain the core candidate without treating previously viewed history as fresh sealed OOS.

**Architecture:** A new `research::ten_minute_m0_dataset` module owns read-only SQLite extraction, CSV reconciliation, causal microstructure aggregation, quality auditing, and immutable artifact-directory finalization. The existing M0 trainer gains an explicit dataset input path while retaining its current markout-CSV path. All work remains Research/Shadow and fails closed before training when authoritative core gates fail.

**Tech Stack:** Rust, rusqlite, serde/serde_json, SHA-256, existing CSV parser/escaping, Clap CLI, deterministic chronological research fixtures, Cargo integration tests.

---

### Task 1: Define the canonical core dataset contract

**Files:**
- Create: `src/research/ten_minute_m0_dataset.rs`
- Modify: `src/research/mod.rs`
- Create: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write the failing schema test**

Create a fixture with a minimal valid `TenMinutePricingContextV1` and assert the
wished-for API produces one `M0CoreRowV1` whose identity, label audit fields,
context, and missingness are explicit:

```rust
let row = core_row_from_parts(valid_task(), timely_evidence(), result_identity())?;
assert_eq!(row.schema_version, "ten_minute_m0_core.v1");
assert_eq!(row.sample_time_ms - row.window_start_ms, 1_000);
assert_eq!(row.target_ms - row.window_start_ms, 600_000);
assert_eq!(row.actual_up, 1.0);
assert_eq!(row.settlement_source, "AggTradeLast");
assert!(row.feature_context.base.mfe_bps.is_none());
assert!(row.feature_context.base.mae_bps.is_none());
assert_eq!(row.feature_context.base.strike_cross_count, 0);
```

Also assert `M0RejectionReasonV1` has stable serializable variants for late,
unsettled, non-M0, capture-delay, duplicate, protocol, target, context,
evidence, result, contract, CSV-reconciliation, and future-source failures.

**Step 2: Run the test and verify RED**

Run:

```bash
cargo test --test ten_minute_m0_dataset_builder core_contract -- --nocapture
```

Expected: compilation fails because the dataset module and types do not exist.

**Step 3: Implement the minimal schema and pure admission function**

Add serializable types:

```rust
pub struct M0CoreRowV1 {
    pub schema_version: String,
    pub settlement_id: String,
    pub event_cluster_id: String,
    pub sample_id: String,
    pub window_start_ms: i64,
    pub sample_time_ms: i64,
    pub target_ms: i64,
    pub evidence_ts_ms: i64,
    pub settlement_lag_ms: i64,
    pub settlement_source: String,
    pub strike_price: f64,
    pub settlement_price: f64,
    pub actual_up: f64,
    pub flat: bool,
    pub raw_structural_up_probability: f64,
    pub feature_version: String,
    pub protocol_hash: String,
    pub feature_context: TenMinutePricingContextV1,
}
```

Keep raw SQLite DTOs private. Make admission pure and enforce the approved M0,
600-second target, timestamp, evidence, protocol, finite-number, and leakage
rules. Clear MFE/MAE and reset strike-cross count before returning a row.

**Step 4: Run the focused test and verify GREEN**

Run the same command. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/mod.rs src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: define canonical M0 core dataset"
```

### Task 2: Extract a stable M0 cohort from SQLite

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing SQLite fixture tests**

Build a temporary SQLite fixture using the production settlement schema. Insert
valid, late, unsettled, M3, capture-delay, conflicting, and duplicate M0 tasks.
Assert:

```rust
let snapshot = load_core_sqlite_snapshot(&db, cutoff_ms, &protocol)?;
assert_eq!(snapshot.accepted.len(), 1);
assert_eq!(snapshot.rejections.count(LateSettlement), 1);
assert_eq!(snapshot.rejections.count(Unsettled), 1);
assert_eq!(snapshot.rejections.count(NonM0), 1);
assert_eq!(snapshot.rejections.count(CaptureDelay), 1);
assert_eq!(snapshot.high_water.task_rowid, expected_rowid);
```

Add a second test that opens the loader, inserts another task through a separate
connection after the read transaction begins, and proves the current snapshot
does not change.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset_builder sqlite_snapshot -- --nocapture
```

Expected: FAIL because no SQLite snapshot loader exists.

**Step 3: Implement the read-only loader**

Open with `SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX`, set a busy timeout,
begin a deferred read transaction, validate required tables/columns, freeze
maximum task/result row identities and cutoff, and query only
`ten_minute_pricing:*` tasks. Join evidence and results, decode typed payloads,
run the pure admission function, then deterministically deduplicate by event.

Do not mutate the live database, create indexes, checkpoint WAL, or use
`immutable=1`.

**Step 4: Run and verify GREEN**

Run the focused SQLite tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: extract stable M0 SQLite snapshots"
```

### Task 3: Reconcile authoritative SQLite rows with settled markout CSV

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing reconciliation tests**

Create matching and mismatching v4 markout fixtures. Prove matching rows pass,
while settlement ID, event ID, target, lag, source, and outcome mismatches emit
exact field-level blockers. Prove a SQLite row newer than the frozen CSV source
cutoff is reported as pending reconciliation rather than a false mismatch.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset_builder reconciliation -- --nocapture
```

Expected: FAIL because reconciliation is missing.

**Step 3: Implement deterministic reconciliation**

Reuse `load_ten_minute_pricing_markouts_for_protocol`. Index eligible CSV rows
by settlement ID and compare the approved identity and label fields. Return a
typed `M0ReconciliationV1` containing matched, pending, CSV-only, SQLite-only,
and conflicting identities. Core publication fails only for conflicts inside
the common frozen cutoff.

**Step 4: Run and verify GREEN**

Run the focused reconciliation tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: reconcile M0 SQLite and CSV labels"
```

### Task 4: Aggregate causal pre-M0 microstructure features

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing window-boundary tests**

Create depth-delta, behavior-window, and state-sample fixtures at M0 minus 121,
120, 60, 30, 15, 5, zero, and plus one second. Assert the five aggregate
windows include their lower boundary and M0, exclude older records, and reject
the post-M0 record.

Assert exact sums/counts for:

- bid/ask cancel, add, and execute quantities;
- pulling, refill, and execute counts;
- cancel/execute ratio and bid/ask asymmetry;
- maximum churn and vacuum;
- add-then-cancel and cancel-then-refill quantities/shares;
- rapid-execution and suspected-spoof counts;
- source row count, covered milliseconds, and last-source age.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset_builder microstructure_windows -- --nocapture
```

Expected: FAIL because causal aggregation is missing.

**Step 3: Implement streaming parsers and aggregation**

Add strict header-indexed parsers using the existing CSV parser. Stream files
in timestamp order, reject incompatible schemas, and maintain a bounded deque
for the maximum 120-second lookback. Emit one `M0MicrostructureRowV1` per core
event with five `CausalWindowAggregateV1` values and explicit source coverage.

Deduplicate repeated state observations by observation ID. Treat blank optional
quantities as missing, never zero. Track any post-M0 candidate in the audit and
never aggregate it.

**Step 4: Run and verify GREEN**

Run the focused microstructure tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: aggregate causal M0 microstructure"
```

### Task 5: Audit feature eligibility and version/date contamination

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing quality-gate tests**

Build synthetic chronological core rows with one stable feature, one constant,
one completely missing, one missing in a session, and one available only during
the final date block. Assert only the stable feature is eligible.

Freeze these protocol thresholds in `M0DatasetQualityConfigV1`:

```rust
min_overall_coverage: 0.80,
min_session_coverage: 0.70,
min_daily_coverage: 0.50,
max_daily_coverage_spread: 0.40,
min_enhanced_events: 1_000,
min_enhanced_span_hours: 168,
min_enhanced_events_per_session: 100,
```

Prove the three currently empty features are audited as `completely_missing`
and are not silently encoded as zero.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset_builder feature_eligibility -- --nocapture
```

Expected: FAIL because quality auditing is missing.

**Step 3: Implement the audit**

Calculate finite-value count, missing rate, min/max, constancy, daily coverage,
session coverage, coverage spread, first/last availability, and eligibility
reasons for every core and enhancement feature. Use only the chronological
training cohort to decide eligibility. Report outcome balance but never use it
to include, exclude, or rebalance rows.

**Step 4: Run and verify GREEN**

Run the focused quality tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: audit M0 feature eligibility"
```

### Task 6: Write immutable deterministic dataset artifacts

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing artifact tests**

Build the same fixture twice with the same cutoff and assert byte-identical
`core.csv`, `microstructure.csv`, `joined.csv`, `rejected.csv`, `audit.json`,
and `manifest.json` content hashes. Inject a failure before finalization and
assert no final output directory exists and an earlier valid directory is
unchanged.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_dataset_builder deterministic_artifacts -- --nocapture
```

Expected: FAIL because artifact writing is missing.

**Step 3: Implement staging and finalization**

Write all canonical files to a uniquely named sibling staging directory. Sort
rows canonically, use stable headers and numeric formatting, sync files, compute
SHA-256, write audit then manifest, reopen and verify every count/hash, sync the
directory, and rename the staging directory to its immutable final name.

Refuse to overwrite an existing final directory with different content. Clean
only the staging directory created by the failed build.

**Step 4: Run and verify GREEN**

Run the artifact tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: persist deterministic M0 datasets"
```

### Task 7: Add the research dataset CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_m0_dataset_builder.rs`

**Step 1: Write failing CLI parsing and smoke tests**

Add parsing coverage for:

```text
ten-minute-m0-build-dataset
  --config <path>
  --settlement-db <path>
  --markouts <path>
  --microstructure-samples <path>
  --depth-behavior <path>
  --depth-delta <path>
  --output-dir <path>
  --cutoff-ms <optional>
```

Add a fixture smoke test proving the CLI writes all six artifacts and prints
core accepted/rejected, enhancement matched, leakage rejected, feature blocked,
and readiness counts. Assert the command contains no Paper/Live registration.

**Step 2: Run and verify RED**

```bash
cargo test main::tests::parse_ten_minute_m0_build_dataset -- --exact
cargo test --test ten_minute_m0_dataset_builder cli_builds_audited_dataset -- --exact
```

Expected: FAIL because the command does not exist.

**Step 3: Implement the CLI wiring**

Add `Command::TenMinuteM0BuildDataset`, resolve omitted sources from existing
config fields, default output to a new immutable research-run directory, call
the research builder, and print concise Chinese audit results. Keep orchestration
thin; all admission and aggregation logic remains in `research`.

**Step 4: Run and verify GREEN**

Run both focused tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs src/research/ten_minute_m0_dataset.rs tests/ten_minute_m0_dataset_builder.rs
git commit -m "feat: add M0 dataset build command"
```

### Task 8: Train the core model from the canonical dataset

**Files:**
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `tests/ten_minute_m0_training.rs`
- Modify: `tests/ten_minute_m0_cli.rs`

**Step 1: Write failing dataset-training tests**

Add a loader that converts `core.csv` rows to existing `M0TrainingRow` values
using only features marked eligible by `audit.json`. Assert the three empty
features cannot enter frozen specs. Assert changing the historical holdout
labels does not change candidate selection or fitted parameters.

Add CLI parsing for `ten-minute-m0-train --dataset-dir <path>` and reject using
`--dataset-dir` together with legacy `--path`.

**Step 2: Run and verify RED**

```bash
cargo test --test ten_minute_m0_training canonical_dataset -- --nocapture
cargo test --test ten_minute_m0_cli dataset_dir -- --nocapture
```

Expected: FAIL because canonical dataset training is unavailable.

**Step 3: Implement minimal training handoff**

Load and verify the manifest and hashes, require all core publication gates,
build training rows, freeze eligible feature specs from the training cohort,
and reuse the existing candidate ladder and expanding-OOF calibration. Rename
the old sealed report label for this historical rebuild to
`historical_chronological_holdout`; future-OOS state begins after the newly
frozen artifact timestamp.

No-winner behavior continues to preserve existing artifacts.

**Step 4: Run and verify GREEN**

Run the focused training and CLI tests. Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_dataset.rs src/research/ten_minute_m0_probability.rs src/main/cli.rs src/main/dispatch.rs tests/ten_minute_m0_training.rs tests/ten_minute_m0_cli.rs
git commit -m "feat: train M0 from canonical datasets"
```

### Task 9: Real-data build, retraining dry run, and full verification

**Files:**
- Modify: `docs/operations/ten-minute-m0-probability.md`
- Test: existing M0, settlement, CLI, and full Cargo suites

**Step 1: Run focused regression tests**

```bash
cargo test --test ten_minute_m0_dataset_builder
cargo test --test ten_minute_m0_dataset
cargo test --test ten_minute_m0_training
cargo test --test ten_minute_m0_validation
cargo test --test ten_minute_m0_cli
cargo test --test ten_minute_m0_runtime
```

Expected: all PASS.

**Step 2: Build the real dataset without modifying sources**

Run the release command with an explicit new
`artifacts/research_runs/ten_minute_m0_dataset_<run_id>` output. Record the
source cutoff, accepted/rejected counts, reconciliation status, feature
coverage, enhancement event coverage, hashes, and all blockers.

Expected: core dataset is published only if authoritative gates pass;
enhancement remains research-only while below 1,000 complete events.

**Step 3: Retrain into temporary artifact paths**

Run `ten-minute-m0-train --dataset-dir <real-build>` with every model and
validation output directed to a new `/private/tmp` directory.

Expected: an auditable selected candidate or an auditable no-winner result. No
configured model, Paper, or Live artifact is replaced.

**Step 4: Document evidence**

Update operations documentation with the immutable dataset path/hash, all data
quality findings, eligible feature set, model metrics, and the explicit
historical-holdout/future-OOS distinction.

**Step 5: Run complete verification**

```bash
cargo fmt --check
cargo test
cargo build --release
git diff --check
git status --short
```

Expected: formatting, all tests, release build, and diff checks succeed; only
intentional documentation/code changes remain.

**Step 6: Commit**

```bash
git add docs/operations/ten-minute-m0-probability.md
git commit -m "docs: record canonical M0 dataset evidence"
```
