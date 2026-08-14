# M0 Lead5m Challenger And Compact Depth Archive Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve seven days of causal one-second depth behavior and train a separately identified Lead5m challenger against the canonical ten-minute M0 outcome without changing Paper or Live behavior.

**Architecture:** Liquidity owns deterministic one-second aggregation, storage publishes verified immutable UTC-hour gzip partitions, and research loads only records closed by M0. Lead5m uses a separate immutable enrichment dataset and model artifact that references the canonical M0 core hash; it is selected only on identical chronological events against constant, raw, active-quote, and Internal benchmarks.

**Tech Stack:** Rust 2024, serde, flate2, sha2, clap, chrono, CSV helpers, cargo tests.

---

## Execution rules

- Work in `/Users/dongqing/trading_system/.worktrees/ten-minute-m0-probability` on `codex/ten-minute-m0-probability`.
- Keep every change Research-only. Do not register a model with Paper or Live and do not change strategy direction or execution.
- Use test-driven development: add one focused failing test, confirm the expected failure, implement the smallest production change, then rerun the focused test.
- Preserve the existing raw depth tape and its size-based rotation.
- Never mutate an existing canonical dataset or model artifact. Publish to a temporary path, validate it, and atomically replace only when all gates pass.
- Commit after each task. Run the full regression and release build before claiming completion.

### Task 1: Add the compact-archive configuration contract

**Files:**

- Modify: `src/config/research.rs`
- Modify: `src/config/tests.rs`
- Modify: `config.yaml`

**Step 1: Write failing configuration tests**

Add assertions that the default research configuration contains:

```rust
assert!(cfg.microstructure.depth_compact_archive_enabled);
assert_eq!(
    cfg.microstructure.depth_compact_archive_root,
    "artifacts/research_streams/depth_compact_v1"
);
assert_eq!(cfg.microstructure.depth_compact_retention_days, 7);
```

Add a YAML override test proving that all three fields deserialize and remain independent of `depth_delta_tape_max_bytes` and `depth_delta_tape_max_archives`.

**Step 2: Run the focused test and confirm RED**

Run:

```bash
cargo test config::tests --lib
```

Expected: compilation fails because the compact archive fields do not exist.

**Step 3: Add defaults and sample configuration**

Extend `MicrostructureSampleConfig` with:

```rust
pub depth_compact_archive_enabled: bool,
pub depth_compact_archive_root: String,
pub depth_compact_retention_days: u32,
```

Use serde defaults so old configuration files continue to load. Reject a retention value of zero in the existing configuration validation path. Document the fields in `config.yaml`; do not alter raw-tape rotation defaults.

**Step 4: Run focused tests and confirm GREEN**

Run:

```bash
cargo test config::tests --lib
```

**Step 5: Commit**

```bash
git add src/config/research.rs src/config/tests.rs config.yaml
git commit -m "feat: configure compact depth archive"
```

### Task 2: Implement deterministic one-second depth aggregation

**Files:**

- Create: `src/liquidity/depth_compact_archive.rs`
- Modify: `src/liquidity/mod.rs`
- Create: `tests/depth_compact_archive.rs`

**Step 1: Write failing aggregation tests**

Cover these cases with hand-built `DepthDeltaTapeRow` and `DepthBehaviorWindowRow` inputs:

1. Multiple updates in one second produce exactly one row.
2. UTC second boundary creates two rows in chronological order.
3. Bid/ask add, cancel, execute quantities and pulling/refill counts sum correctly.
4. Cancel-to-execute remains `None` when execution quantity is zero.
5. Cancel asymmetry, maximum churn/vacuum, lifecycle quantities, rapid-execution count, and suspected-spoof count are deterministic.
6. An event timestamp later than the bucket close is not leaked into that bucket.
7. A late row for an already-emitted second is rejected and counted.

Define the expected public contract in the test:

```rust
let mut accumulator = DepthSecondAccumulator::new("BTCUSDT");
let emitted = accumulator.push(depth_row, behavior_row)?;
let tail = accumulator.flush()?;
```

**Step 2: Run the focused test and confirm RED**

Run:

```bash
cargo test --test depth_compact_archive aggregation
```

Expected: unresolved module/types.

**Step 3: Implement the record and accumulator**

Create versioned `DepthCompactSecondV1` with:

- `schema_version`, `symbol`, `bucket_start_ms`, `bucket_end_ms`;
- last exchange and receive timestamps;
- input-row and distinct-update counts;
- bid/ask add, cancel, execute quantities;
- bid/ask pulling/refill counts;
- add-then-cancel and cancel-then-refill quantities;
- nullable cancel-to-execute ratio and cancel asymmetry;
- maximum churn and vacuum scores;
- rapid-execution and suspected-spoof counts;
- late/dropped source row counts and quality flags.

Use integer millisecond buckets and finite-number checks. Calculate derived ratios only during emission. Do not infer missing values as zero when the denominator is unavailable.

**Step 4: Run focused tests and confirm GREEN**

Run:

```bash
cargo test --test depth_compact_archive aggregation
```

**Step 5: Commit**

```bash
git add src/liquidity/depth_compact_archive.rs src/liquidity/mod.rs tests/depth_compact_archive.rs
git commit -m "feat: aggregate causal depth seconds"
```

### Task 3: Publish immutable verified hourly partitions

**Files:**

- Modify: `src/liquidity/depth_compact_archive.rs`
- Modify: `tests/depth_compact_archive.rs`

**Step 1: Write failing publisher tests**

Use a temporary root and verify:

1. An active UTC hour is written only to staging.
2. Hour rollover produces `YYYY/MM/DD/HH.csv.gz` and `HH.manifest.json`.
3. The gzip round-trips to the original CSV rows.
4. Manifest row count, first/last bucket, uncompressed SHA-256, gzip SHA-256, schema, symbol, and hour are correct.
5. Re-publishing identical content is idempotent.
6. Different content for an existing hour returns an immutable-conflict error.
7. A restart resumes a valid staging file without duplicating its header or rows.
8. Corrupt headers, out-of-hour rows, and non-monotonic staging rows fail closed.
9. `shutdown()` finalizes the current non-empty hour.

**Step 2: Run the focused tests and confirm RED**

Run:

```bash
cargo test --test depth_compact_archive publisher
```

Expected: publisher API is absent.

**Step 3: Implement publication**

Add `DepthCompactArchiveWriter` and `DepthCompactPartitionManifestV1`.

- Build final paths from UTC hour, never the local timezone.
- Write staging CSV beneath the partition directory.
- Flush and `sync_all` before validation.
- Compress with `flate2` to a unique temporary gzip file.
- Reopen and decompress the temporary gzip, validating schema, row count, order, hour bounds, and SHA-256.
- Write and sync a temporary manifest.
- Rename gzip and manifest atomically into final names.
- If a final partition exists, accept it only when its verified manifest hashes match.
- Preserve staging data after any publish error.

Do not call external `gzip` and do not reuse the destructive size-rotation helper.

**Step 4: Implement scoped retention tests and logic**

Add a test with finalized partitions at 8, 7, and 1 days old. Confirm cleanup removes only verified partitions older than the configured cutoff and never touches staging, corrupt, unrelated, or raw-tape files.

**Step 5: Run focused tests and confirm GREEN**

Run:

```bash
cargo test --test depth_compact_archive
```

**Step 6: Commit**

```bash
git add src/liquidity/depth_compact_archive.rs tests/depth_compact_archive.rs
git commit -m "feat: publish immutable hourly depth archive"
```

### Task 4: Integrate the archive into the non-blocking depth recorder

**Files:**

- Modify: `src/liquidity/tape_recorder.rs`
- Modify: `src/liquidity/engine/mod.rs`
- Modify: `src/liquidity/storage_slo.rs`
- Modify: `tests/depth_compact_archive.rs`

**Step 1: Write failing recorder tests**

Add tests proving:

1. A batch still appends the existing raw tape and behavior CSV unchanged.
2. The same batch feeds the compact accumulator when enabled.
3. Disabled compact recording creates no archive paths.
4. Graceful recorder shutdown calls the compact writer shutdown/finalize path.
5. Compact publication failure increments a health counter but does not block raw recording or the market stream.
6. Queue drops and late rows appear in the compact/SLO snapshot.

**Step 2: Run the focused tests and confirm RED**

Run:

```bash
cargo test liquidity::tape_recorder --lib
```

**Step 3: Introduce a shutdown-aware sink**

Replace the write-only closure inside the worker with a small private sink trait:

```rust
trait DepthTapeSink: Send + 'static {
    fn write_batch(&mut self, batch: DepthTapeBatch) -> Result<()>;
    fn shutdown(&mut self) -> Result<()>;
}
```

The production sink owns the raw writers plus an optional `DepthCompactArchiveWriter`. Test sinks may use an adapter. Drain queued batches first, then call `shutdown()` exactly once.

**Step 4: Wire configuration and SLO output**

Pass the compact root, retention, and enabled flag from the research configuration. Extend the existing recorder/storage SLO structure with:

- written seconds;
- missing seconds;
- late rows;
- dropped rows;
- publish failures;
- oldest/newest finalized UTC hour.

Errors must degrade this research stream without terminating liquidity ingestion.

**Step 5: Run focused regression and confirm GREEN**

Run:

```bash
cargo test liquidity::tape_recorder --lib
cargo test --test depth_compact_archive
cargo test --test microstructure_upgrade
```

**Step 6: Commit**

```bash
git add src/liquidity/tape_recorder.rs src/liquidity/engine/mod.rs src/liquidity/storage_slo.rs tests/depth_compact_archive.rs
git commit -m "feat: record compact depth archive asynchronously"
```

### Task 5: Load compact depth partitions causally for M0 research

**Files:**

- Modify: `src/liquidity/depth_compact_archive.rs`
- Modify: `src/research/ten_minute_m0_dataset.rs`
- Modify: `src/main.rs`
- Modify: `tests/depth_compact_archive.rs`
- Modify: `tests/ten_minute_m0_dataset.rs`

**Step 1: Write failing archive-loader tests**

Build partitions spanning an M0 boundary and assert that a query ending at `m0_ms`:

- reads both finalized gzip partitions and a validated active staging file;
- includes only rows with `bucket_end_ms <= m0_ms`;
- never includes a post-M0 second;
- deduplicates identical staging/final records;
- rejects hash-invalid finalized partitions;
- returns explicit coverage start, end, missing seconds, and quality state.

**Step 2: Run the focused test and confirm RED**

Run:

```bash
cargo test --test depth_compact_archive loader
```

**Step 3: Implement the causal loader**

Add a range loader that verifies every manifest before decoding rows. Return a typed coverage report rather than silently skipping invalid hours.

**Step 4: Add compact-source support to the M0 dataset builder**

Add a CLI argument:

```text
--depth-compact-root artifacts/research_streams/depth_compact_v1
```

Aggregate causal 5/15/30/60/120-second features only from compact rows closed by M0. Keep existing historical sources readable, but identify their source protocol in the audit and never merge incompatible feature values under one name.

**Step 5: Run focused tests and confirm GREEN**

Run:

```bash
cargo test --test depth_compact_archive loader
cargo test --test ten_minute_m0_dataset
```

**Step 6: Commit**

```bash
git add src/liquidity/depth_compact_archive.rs src/research/ten_minute_m0_dataset.rs src/main.rs tests/depth_compact_archive.rs tests/ten_minute_m0_dataset.rs
git commit -m "feat: load compact depth causally at M0"
```

### Task 6: Build an immutable Lead5m enrichment dataset

**Files:**

- Create: `src/research/ten_minute_m0_lead5m.rs`
- Modify: `src/research/mod.rs`
- Modify: `src/main.rs`
- Create: `tests/ten_minute_m0_lead5m.rs`

**Step 1: Write failing admission tests**

Construct a small canonical core dataset and Poly markout file. Cover:

1. Valid unique M0 row is admitted.
2. M1/M2, untimely, unresolved, stale, invalid probability, negative quote age, or non-finite/negative spread rows are rejected.
3. Duplicate event cluster is a blocker, not first-row-wins.
4. Target, outcome, settlement protocol, or event-time conflict is a blocker.
5. Missing Poly input remains missing and is never imputed to 0.5.
6. Output order and 60/20/20 cohort assignments exactly follow canonical core event order.

**Step 2: Run the focused test and confirm RED**

Run:

```bash
cargo test --test ten_minute_m0_lead5m
```

**Step 3: Implement strict reconciliation**

Reuse `load_poly_two_leg_markouts` and introduce:

- `Lead5mDatasetRowV1`;
- `Lead5mDatasetAuditV1` with admitted/rejected counts by reason;
- `Lead5mDatasetManifestV1` containing dataset ID, canonical core dataset ID and `core.csv` SHA-256, Poly source path/SHA-256/cutoff, builder configuration, row count, first/last event, and output SHA-256.

Write `lead5m.csv`, `audit.json`, and `manifest.json` to a temporary dataset directory and atomically rename the directory only after verification. Existing dataset IDs are immutable.

**Step 4: Add the builder CLI**

Add:

```text
ten-minute-m0-build-lead5m-dataset
  --core-dataset-dir ...
  --poly-markouts ...
  --output-dir ...
  --dataset-id ...
  --max-capture-delay-ms ...
  --max-quote-age-ms ...
```

Print admitted rows and every blocker count. Exit non-zero on manifest/hash/protocol conflicts.

**Step 5: Run focused tests and CLI help**

Run:

```bash
cargo test --test ten_minute_m0_lead5m
cargo run --quiet -- ten-minute-m0-build-lead5m-dataset --help
```

**Step 6: Commit**

```bash
git add src/research/ten_minute_m0_lead5m.rs src/research/mod.rs src/main.rs tests/ten_minute_m0_lead5m.rs
git commit -m "feat: build immutable Lead5m M0 dataset"
```

### Task 7: Add separately identified Lead5m model features and inference

**Files:**

- Modify: `src/alpha/ten_minute_m0_probability.rs`
- Modify: `src/features/ten_minute_m0_probability.rs`
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `tests/ten_minute_m0_probability.rs`

**Step 1: Write failing identity and inference tests**

Add serialization and prediction tests for:

```rust
M0ModelKind::Lead5mChallenger
M0ModelFeature::Lead5m(...)
M0ProbabilityInput::Lead5m(...)
```

Verify:

- old Internal and exact Poly artifacts still deserialize unchanged;
- Lead5m requires a finite fresh active-leg probability and finite spread/quote age;
- optional 10s/30s changes stay missing when absent;
- no Lead5m input can be presented as `PolyChallenger`;
- model output remains clipped and finite.

**Step 2: Run the focused test and confirm RED**

Run:

```bash
cargo test --test ten_minute_m0_probability lead5m
```

**Step 3: Implement separate types**

Add `M0Lead5mFeature` and `M0Lead5mInput`. Extend exhaustive matches without changing existing model semantics or artifact versions. Runtime loaders must continue ignoring Lead5m unless the research CLI explicitly requests it.

**Step 4: Run focused tests and compiler-led regressions**

Run:

```bash
cargo test --test ten_minute_m0_probability
cargo test alpha::ten_minute_m0_probability --lib
cargo test features::ten_minute_m0_probability --lib
```

**Step 5: Commit**

```bash
git add src/alpha/ten_minute_m0_probability.rs src/features/ten_minute_m0_probability.rs src/research/ten_minute_m0_probability.rs tests/ten_minute_m0_probability.rs
git commit -m "feat: add separate Lead5m model identity"
```

### Task 8: Train and gate Lead5m on identical chronological events

**Files:**

- Modify: `src/research/ten_minute_m0_lead5m.rs`
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `tests/ten_minute_m0_lead5m.rs`
- Modify: `tests/ten_minute_m0_probability.rs`

**Step 1: Write failing training and gate tests**

Use synthetic chronological data to prove:

1. Split boundaries are inherited from the canonical dataset and cannot be recomputed from admitted-only rows.
2. Training feature selection and calibration use expanding OOF predictions only.
3. Selection metrics are paired on identical event IDs.
4. Reports contain Brier and Log Loss for 0.25, training-rate constant, raw structural, active quote, selected Internal, and Lead5m.
5. Missing paired Internal predictions adds `paired_internal_model_unavailable` and blocks promotion.
6. Lead5m must improve both Brier and Log Loss under configured tolerances against every required benchmark.
7. High-confidence wrong predictions trigger the existing confidence-quality gate.
8. A rejected run leaves an existing model artifact byte-identical.
9. A passing synthetic run writes a model whose kind is `Lead5mChallenger`.

**Step 2: Run the focused tests and confirm RED**

Run:

```bash
cargo test --test ten_minute_m0_lead5m training
```

**Step 3: Implement the candidate ladder**

Reuse the existing M0 fitting, calibration, and metric primitives where their semantics match. Do not copy a second calibration implementation. Freeze feature specification on training, select on chronological selection, report the final historical holdout once, and preserve the distinction between historical holdout and future OOS.

Create a Lead5m-specific audit containing paired event counts, cohort coverage, candidate metrics, benchmark deltas, rejection reasons, feature stability, and calibration diagnostics.

**Step 4: Run focused tests and confirm GREEN**

Run:

```bash
cargo test --test ten_minute_m0_lead5m
cargo test --test ten_minute_m0_probability
```

**Step 5: Commit**

```bash
git add src/research/ten_minute_m0_lead5m.rs src/research/ten_minute_m0_probability.rs tests/ten_minute_m0_lead5m.rs tests/ten_minute_m0_probability.rs
git commit -m "feat: train and gate Lead5m challenger"
```

### Task 9: Wire the research-only training CLI and safe artifact publication

**Files:**

- Modify: `src/main.rs`
- Modify: `src/research/ten_minute_m0_probability.rs`
- Modify: `README.md`
- Modify: `docs/research-runbook.md`
- Modify: `tests/ten_minute_m0_lead5m.rs`

**Step 1: Write failing CLI/no-winner tests**

Test that `ten-minute-m0-train` accepts:

```text
--lead5m-dataset-dir ...
--lead5m-model ...
--lead5m-audit ...
```

and that:

- absent Lead5m arguments leave current behavior unchanged;
- a rejected Lead5m run prints all blockers and does not create/replace a model;
- a passing run publishes model and audit atomically;
- no command registers the model with Paper or Live.

**Step 2: Run focused tests and confirm RED**

Run:

```bash
cargo test --test ten_minute_m0_lead5m cli
```

**Step 3: Implement CLI wiring and operational output**

Show plain-language output with:

- dataset identity and hashes;
- train/selection/holdout paired counts;
- every benchmark Brier/Log Loss;
- calibration change;
- promotion decision and exact rejection reasons;
- explicit `研究模型，未接入 Paper/Live` status.

Write documentation commands for collection, dataset build, training dry run, and inspection.

**Step 4: Run focused tests and help output**

Run:

```bash
cargo test --test ten_minute_m0_lead5m
cargo run --quiet -- ten-minute-m0-train --help
```

**Step 5: Commit**

```bash
git add src/main.rs src/research/ten_minute_m0_probability.rs README.md docs/research-runbook.md tests/ten_minute_m0_lead5m.rs
git commit -m "feat: expose Lead5m research training CLI"
```

### Task 10: Build real artifacts, measure quality, and complete regression

**Files:**

- Create: `artifacts/ten_minute_m0/lead5m/<dataset-id>/` only through the CLI
- Create: `artifacts/ten_minute_m0/models/lead5m_candidate.json` only if gates pass
- Create: `artifacts/ten_minute_m0/audits/lead5m_<dataset-id>.json`
- Modify documentation only if the real run reveals a corrected command or known limitation

**Step 1: Verify one compact partition end to end**

Start the supervised research pipeline with compact recording enabled. After an hour boundary or a controlled graceful stop, verify:

- gzip and manifest exist;
- hashes and row counts verify;
- rows are chronological and one per second/symbol;
- restart resumes/finalizes without conflict;
- raw tape behavior is unchanged.

Do not start formal trading.

**Step 2: Build the real Lead5m dataset**

Use the current canonical M0 dataset and `logs/poly_two_leg_markouts_v4.csv`, writing a new immutable dataset ID. Record admitted/rejected counts and verify the core and source hashes.

**Step 3: Run a training dry run**

Produce the complete paired report. Specifically report:

- chronological cohort counts;
- UP/DOWN class balance by cohort;
- quote freshness and spread distributions;
- constant/raw/active-quote/Internal/Lead5m Brier and Log Loss;
- AUC as a secondary ranking metric;
- high-confidence wrong-prediction rates;
- all promotion blockers.

If any required benchmark or coverage is absent, keep no-winner status. Do not relax gates to force an artifact.

**Step 4: Run formatting and focused suites**

Run:

```bash
cargo fmt --all -- --check
cargo test --test depth_compact_archive
cargo test --test ten_minute_m0_lead5m
cargo test --test ten_minute_m0_dataset
cargo test --test ten_minute_m0_probability
cargo test --test microstructure_upgrade
```

**Step 5: Run full verification**

Run:

```bash
cargo test --all-targets
cargo build --release
git diff --check
git status --short
```

Expected: all commands pass; only intentionally generated research artifacts remain untracked or are explicitly ignored. Do not commit large generated data.

**Step 6: Commit final documentation corrections if needed**

```bash
git add README.md docs/research-runbook.md
git commit -m "docs: record compact depth and Lead5m workflow"
```

## Completion criteria

The implementation is complete only when:

- compact one-second depth recording survives rollover and restart;
- finalized partitions are immutable and hash-verifiable;
- at least seven-day retention is configurable without changing raw retention;
- M0 loading demonstrably excludes every post-M0 second;
- Lead5m data is separately identified and traceable to canonical core/source hashes;
- every selection comparison uses identical event IDs and chronological cohorts;
- no-winner runs preserve existing artifacts byte-for-byte;
- Paper and Live behavior are unchanged;
- focused tests, full tests, release build, and diff checks pass;
- the real-data report states the measured quality honestly, even if no model wins.
