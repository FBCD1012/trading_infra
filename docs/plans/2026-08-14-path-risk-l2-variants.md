# PathRisk L2 Variants Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a reproducible fixed-L2 PathRisk pre-training sweep and run it on the current real dataset for L2 values 0.1, 0.3, 1.0, and 3.0.

**Architecture:** Keep the existing PathRisk dataset, model, labels, and inference unchanged. Add a research-layer sweep module that trains the existing model four times with singleton L2 grids, reconstructs the shared chronological holdout, compares candidate predictions, and persists immutable per-candidate artifacts plus one report. Expose it only through a standalone PathRisk CLI subcommand; do not modify the active OOS runtime.

**Tech Stack:** Rust, serde JSON artifacts, clap CLI, existing PathRisk training/inference code, cargo integration tests.

---

### Task 1: Fixed-L2 sweep core

**Files:**
- Create: `src/research/ten_minute_path_risk/l2_sweep.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_path_risk_l2_sweep.rs`

**Step 1: Write the failing tests**

Add tests proving that a sweep:

- accepts the exact ordered L2 set `[0.1, 0.3, 1.0, 3.0]`;
- trains every candidate with its fixed singleton L2 value;
- gives every candidate the same dataset identity, cutoff, and phase split counts;
- produces deterministic unique candidate IDs;
- rejects duplicate, non-finite, zero, and negative L2 values;
- remains `actionable=false`.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test ten_minute_path_risk_l2_sweep --no-run
```

Expected: compilation fails because the sweep API does not exist.

**Step 3: Implement the minimal sweep API**

Create serializable report structures and:

```rust
pub fn train_path_risk_l2_sweep(
    dataset: &PathRiskDataset,
    l2_values: &[f64],
    base_config: &PathRiskTrainingConfig,
) -> anyhow::Result<PathRiskL2SweepOutput>
```

For every L2 value, clone the base config, replace `l2_grid` with a singleton,
and call the existing `train_path_risk_model`. Bind the sweep identity to the
dataset source identity, cutoff, ordered penalties, and candidate artifact IDs.

**Step 4: Run focused tests and verify GREEN**

Run:

```bash
cargo test --test ten_minute_path_risk_l2_sweep -- --nocapture
```

Expected: all sweep-core tests pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/l2_sweep.rs src/research/ten_minute_path_risk/mod.rs tests/ten_minute_path_risk_l2_sweep.rs
git commit -m "feat: train fixed-L2 PathRisk variants"
```

### Task 2: Pairwise holdout differences and immutable artifacts

**Files:**
- Modify: `src/research/ten_minute_path_risk/l2_sweep.rs`
- Modify: `src/research/ten_minute_path_risk/artifact.rs`
- Test: `tests/ten_minute_path_risk_l2_sweep.rs`

**Step 1: Write the failing tests**

Add tests showing that:

- pairwise metrics use identical holdout window and phase rows;
- the metric averages absolute differences across upper/lower P50/P80/P95
  excursion predictions in bps;
- identical candidates report zero difference;
- every candidate artifact and the sweep report persist atomically;
- an existing output directory is never overwritten.

**Step 2: Run the tests and verify RED**

Run:

```bash
cargo test --test ten_minute_path_risk_l2_sweep -- --nocapture
```

Expected: new assertions fail because pairwise comparison and persistence are
not implemented.

**Step 3: Implement comparison and persistence**

Reconstruct the same grouped chronological split used by training, predict the
shared holdout rows with every frozen candidate, and persist:

```text
<output>/l2_0_1/path_risk_v1.json
<output>/l2_0_3/path_risk_v1.json
<output>/l2_1_0/path_risk_v1.json
<output>/l2_3_0/path_risk_v1.json
<output>/dataset_manifest_v1.json
<output>/l2_sweep_report_v1.json
```

Every write is immutable and `actionable=false` is validated before writing.

**Step 4: Run focused tests and verify GREEN**

Run the focused sweep test and `git diff --check`.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/l2_sweep.rs src/research/ten_minute_path_risk/artifact.rs tests/ten_minute_path_risk_l2_sweep.rs
git commit -m "feat: compare and persist PathRisk L2 sweep"
```

### Task 3: Standalone L2 sweep CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing parser and integration tests**

Test `ten-minute-path-risk l2-sweep` defaults, repeated `--l2` parsing,
immutable output, compact Chinese metrics, and absence of UP/DOWN, majority,
or trading language.

**Step 2: Run tests and verify RED**

Run the parser and PathRisk CLI tests. Expected: the new subcommand is unknown.

**Step 3: Implement the command**

Add defaults for current markout/microstructure sources, penalties
`0.1,0.3,1.0,3.0`, 220 minimum phase windows, 1,200 optimizer iterations, and
the immutable output directory
`artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1`.

Print one compact row per phase/candidate with Pinball, baseline improvement,
coverage, first-side LogLoss, and blockers, followed by pairwise differences.

**Step 4: Run tests and verify GREEN**

Run parser, CLI, sweep, formatting, and diff checks.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main.rs src/main/tests.rs tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add PathRisk L2 sweep command"
```

### Task 4: Real pre-training run and evidence

**Files:**
- Create at runtime: `artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1/*`
- Modify: `docs/plans/2026-08-14-path-risk-l2-variants-design.md`

**Step 1: Build the release binary**

Run:

```bash
cargo build --release --bin trading_system
```

**Step 2: Run the immutable real-data sweep**

Run:

```bash
./target/release/trading_system ten-minute-path-risk l2-sweep \
  --l2 0.1 --l2 0.3 --l2 1.0 --l2 3.0 \
  --min-windows-per-phase 220 \
  --output-dir artifacts/research_runs/ten_minute_path_risk_l2_sweep_v1
```

Record exact counts, losses, baseline improvements, coverage, first-side
metrics, blockers, and pairwise prediction differences. Do not add variants to
the active OOS runtime in this task.

**Step 3: Run final verification**

Run:

```bash
cargo fmt --check
cargo test
python3 scripts/tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
bash -n scripts/start_ten_minute_path_risk.sh
git diff --check
```

Expected: all commands exit zero. Local-port tests may require the approved
unsandboxed test permission.

**Step 4: Record evidence and commit**

Append the real sweep evidence to the design document and commit only the
document. Preserve generated research artifacts under the existing repository
artifact policy and leave the running PathRisk-v1 OOS process untouched.

```bash
git add docs/plans/2026-08-14-path-risk-l2-variants-design.md
git commit -m "docs: record PathRisk L2 sweep evidence"
```
