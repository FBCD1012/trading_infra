# Ten-Minute M4 Recoverable Sample Ledger Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build an isolated M4 v2 research pipeline that audits all known M2/M3 events, keeps exact and verifiably reconstructed rows separate, and trains matched exact-only and blended candidates without guessing missing features.

**Architecture:** Add a recovery ledger beside the existing `research::ten_minute_m4` v1 implementation. Pure recovery and merge logic produces provenance-tagged event-phase rows; artifact code snapshots every input and emits audit plus two validated datasets; the existing chronological trainer is reused through an explicit sample-weight policy. Extend the M2 future recorder with an append-only feature ledger so new events no longer require reconstruction.

**Tech Stack:** Rust, serde/serde_json, csv, SHA-256, existing weighted logistic/chronological M4 training and atomic storage utilities.

---

### Task 1: Freeze the recovery ledger schema and exact-source merge rules

**Files:**
- Create: `src/research/ten_minute_m4/recovery.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_recovery.rs`

**Step 1: Write the failing tests**

Add focused tests that construct exact, reconstructed, partial, and rejected rows. Assert that source quality is ordered `exact > reconstructed > partial > rejected`, exact duplicate rows deduplicate, conflicting exact rows reject the entire event, and every input event appears in the audit with an inclusion or exclusion reason.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_recovery recovery_ledger_ -- --nocapture`

Expected: compilation fails because the recovery types and builder do not exist.

**Step 3: Implement the minimal pure schema and merge logic**

Define versioned `M4RecoveryQuality`, `M4RecoveryMethod`, `M4RecoveryInputRow`, `M4RecoveryLedgerRow`, `M4RecoveryAudit`, and `build_recovery_ledger`. Require a stable event-phase key, causal timestamps, finite values, consistent labels, an explicit reason for non-training rows, and deterministic ordering.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_recovery recovery_ledger_ -- --nocapture`

Expected: all recovery ledger tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/recovery.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_recovery.rs
git commit -m "feat: add auditable M4 recovery ledger"
```

### Task 2: Add mathematically verified frozen-model inversion

**Files:**
- Modify: `src/research/ten_minute_m4/recovery.rs`
- Modify: `tests/ten_minute_m4_recovery.rs`

**Step 1: Write the failing tests**

Create known frozen logistic models, forward-score known `z_remaining` and momentum values, then assert inversion recovers the original values and forward replay matches the saved probability within tolerance. Add rejection tests for saturated probabilities, zero coefficients, model-version mismatch, residual overflow, and an M3 row lacking remaining volatility.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_recovery frozen_probability_ -- --nocapture`

Expected: tests fail because inversion and replay validation are absent.

**Step 3: Implement minimal inversion**

Implement guarded logit inversion using the frozen model's intercept, normalized coefficients, feature means, and scales. Recover M2-Z first, then condition M2 momentum inversion on the recovered distance input. Recover only the direct M3 distance used by its frozen model; classify the row as `partial` when remaining volatility is unavailable instead of constructing M4 `z_remaining`.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_recovery frozen_probability_ -- --nocapture`

Expected: inversion succeeds only for uniquely recoverable and replay-valid rows.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/recovery.rs tests/ten_minute_m4_recovery.rs
git commit -m "feat: verify reconstructed M4 features"
```

### Task 3: Inventory and snapshot every historical input

**Files:**
- Create: `src/research/ten_minute_m4/recovery_artifact.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_recovery_artifact.rs`

**Step 1: Write the failing tests**

Build temporary markout, microstructure, frozen-model, and Future OOS fixtures. Assert every file is snapshotted with original path, bytes, and SHA-256; source mutation during snapshotting fails; missing optional archives are reported; output directories must be empty; and audit totals reconcile with all distinct known event keys.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_recovery_artifact -- --nocapture`

Expected: compilation fails because the v2 artifact builder is missing.

**Step 3: Implement immutable recovery input snapshots**

Add a v2 manifest containing all source identities and frozen recovery tolerances. Parse Future OOS rows without changing the v1 file, join available exact rows from all supplied microstructure archives, add reconstructed/partial rows from frozen predictions, and atomically write `m4_recovery_ledger_v2.csv` plus `m4_recovery_audit_v2.json`.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_recovery_artifact -- --nocapture`

Expected: artifact tests pass and all outputs are immutable and reconciled.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/recovery_artifact.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_recovery_artifact.rs
git commit -m "feat: snapshot M4 recovery sources"
```

### Task 4: Materialize exact-only and blended M4 v2 datasets

**Files:**
- Create: `src/research/ten_minute_m4/dataset_v2.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_dataset_v2.rs`

**Step 1: Write the failing tests**

Assert exact-only excludes reconstructed rows, blended includes only replay-verified reconstructed rows, partial/rejected rows never train, event-phase weights sum to one, reconstruction discount is applied before event normalization, and all phases of one event remain inseparable.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_dataset_v2 -- --nocapture`

Expected: compilation fails because v2 dataset materialization is absent.

**Step 3: Implement the two dataset projections**

Add a v2 row source-quality field and frozen reconstruction weight. Preserve the v1 feature order and model semantics, but use a distinct schema and dataset hash. Refuse to materialize a training row unless all six M4 features are causally available and finite.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_dataset_v2 -- --nocapture`

Expected: both datasets validate and have deterministic identities.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/dataset_v2.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_dataset_v2.rs
git commit -m "feat: build stratified M4 v2 datasets"
```

### Task 5: Train matched exact and reconstructed experiments

**Files:**
- Create: `src/research/ten_minute_m4/recovery_training.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_recovery_training.rs`

**Step 1: Write the failing tests**

Assert both variants receive identical chronological boundaries and event keys where comparable, reconstruction weight selection uses development folds only, holdout is opened once, metrics are emitted overall and by quality/phase/session/volatility, and a blended candidate is rejected when it harms exact holdout probability quality.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_recovery_training -- --nocapture`

Expected: compilation fails because the matched experiment runner is missing.

**Step 3: Reuse existing M4 fitting and metric code**

Add only the orchestration needed to select a fixed reconstruction discount on development OOF and evaluate exact-only versus blended models on the same strict-future exact holdout. Persist source-stratified Brier, Log Loss, AUC, ECE, calibration intercept/slope, high-confidence error rate, fold dispersion, and all blockers.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_recovery_training -- --nocapture`

Expected: matched comparison tests pass without changing v1 training behavior.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/recovery_training.rs src/research/ten_minute_m4/mod.rs tests/ten_minute_m4_recovery_training.rs
git commit -m "feat: compare exact and recovered M4 training"
```

### Task 6: Persist complete causal features for all future M2/M3 predictions

**Files:**
- Modify: `src/research/ten_minute_m2/future_oos.rs`
- Modify: `tests/ten_minute_m2_future_oos.rs`

**Step 1: Write the failing tests**

Assert every newly scored Future OOS event appends a versioned feature-ledger row containing the raw model inputs, observation and source timestamps, source ages, frozen model version, prediction, and label lifecycle. Assert repeated updates are idempotent and incompatible schemas rotate instead of mixing.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m2_future_oos feature_ledger_ -- --nocapture`

Expected: tests fail because no complete feature ledger is persisted.

**Step 3: Implement append-only feature persistence**

Write the feature snapshot at prediction time before settlement. Update the matching row with the eventual label through an atomic state projection while preserving the append-only evidence file. Include enough raw information to build future M4 rows without probability inversion.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m2_future_oos feature_ledger_ -- --nocapture`

Expected: the recorder is append-safe, idempotent, versioned, and readable by the recovery builder.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/future_oos.rs tests/ten_minute_m2_future_oos.rs
git commit -m "feat: preserve future M2 M3 feature rows"
```

### Task 7: Expose an isolated recovery CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Create: `tests/ten_minute_m4_recovery_cli.rs`

**Step 1: Write the failing tests**

Require `ten-minute-m4 recover`, `recovery-status`, and `train-recovered` commands. Assert output includes known events, exact/reconstructed/partial/rejected counts, dataset paths, source hashes, model quality by cohort, blockers, and `研究专用 · 不可执行`.

**Step 2: Run tests to verify RED**

Run: `cargo test --test ten_minute_m4_recovery_cli -- --nocapture`

Expected: CLI parsing or command execution fails because the commands are absent.

**Step 3: Add thin CLI adapters**

Dispatch into the tested artifact and training functions. Do not add a live launcher, strategy integration, automatic promotion, or mutation to existing M2/M3 artifacts.

**Step 4: Run tests to verify GREEN**

Run: `cargo test --test ten_minute_m4_recovery_cli -- --nocapture`

Expected: all recovery CLI tests pass.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m4_recovery_cli.rs
git commit -m "feat: expose isolated M4 recovery workflow"
```

### Task 8: Run the real recovery audit and only then retrain

**Files:**
- Create: `docs/research/2026-08-17-ten-minute-m4-recovery-results.md`
- Create under a new immutable directory: `artifacts/research_runs/ten_minute_m4_recovery_<run_id>/...`

**Step 1: Build the release binary**

Run: `cargo build --release`

Expected: exit code 0.

**Step 2: Run recovery against all verified local sources**

Run the new `ten-minute-m4 recover` command with current markouts, every discovered microstructure archive, frozen M2/M3 models, and Future OOS event table, writing to a new empty run directory.

Expected: audit totals reconcile exactly; no known event disappears without a reason.

**Step 3: Inspect recovery coverage before training**

Record known, exact, reconstructed, partial, rejected, conflicting, and trainable counts. If totals do not reconcile or a source hash changes, stop without training.

**Step 4: Train the matched experiment**

Run `ten-minute-m4 train-recovered` only after the recovery audit passes.

Expected: exact-only and blended results share the declared time boundaries and produce full source-stratified metrics. A candidate is absent unless every release gate passes.

**Step 5: Run focused and full regression verification**

Run:

```bash
cargo test --test ten_minute_m4_recovery
cargo test --test ten_minute_m4_recovery_artifact
cargo test --test ten_minute_m4_dataset_v2
cargo test --test ten_minute_m4_recovery_training
cargo test --test ten_minute_m2_future_oos
cargo test --test ten_minute_m4_recovery_cli
cargo fmt --check
cargo test
```

Expected: every command exits 0 with no failed tests.

**Step 6: Document evidence and commit**

Document exact commands, hashes, recovery counts, dataset identities, matched metrics, limitations, and release decision.

```bash
git add docs/research/2026-08-17-ten-minute-m4-recovery-results.md
git commit -m "docs: record recovered M4 experiment"
```

