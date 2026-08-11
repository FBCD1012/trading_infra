# Crowd Entry v6.2 Provisional Calibration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Produce a reproducible, research-only v6.2 candidate and nested time-ordered calibration report from the fresh lifecycle-aware dataset without changing the configured runtime model or Paper/Live behavior.

**Architecture:** Freeze the three append-only training inputs into a timestamped research directory, validate their schemas and hashes, and run the existing v6.2 purged walk-forward trainer against those immutable files. Candidate, report, and any internally accepted artifact stay inside the research run; runtime configuration remains untouched until a later explicit shadow-loading decision.

**Tech Stack:** Rust/Cargo, existing `trading_system crowd-entry-joint-path` CLI, CSV/JSON artifacts, SHA-256 provenance, `jq`, shell read-only validation.

---

### Task 1: Verify runtime and repository preconditions

**Files:**

- Read: `config.yaml`
- Read: `logs/microstructure_state_samples_v4.csv`
- Read: `logs/microstructure_markouts_v4.csv`
- Read: `logs/crowd_entry_v6_2_clean/signal_monte_carlo_settlements_v1.csv`

**Step 1: Confirm the calibration branch and preserve unrelated files**

Run:

```bash
git status --short --branch
```

Expected: branch `codex/crowd-entry-v6-2-provisional-calibration`; only previously existing unrelated untracked artifacts are present.

**Step 2: Confirm both research services are running**

Run:

```bash
lsof -nP -iTCP:8787 -sTCP:LISTEN
lsof +D /Users/dongqing/trading_system/logs/crowd_entry_v6_2_clean
```

Expected: one Liquidity listener and one Crowd Entry writer. Do not stop either process.

**Step 3: Confirm source schemas**

Run a CSV parser over all three inputs and require every row to match its header width.

Expected: zero malformed rows. The state header includes the four side-specific lifecycle share columns.

### Task 2: Create an immutable research snapshot

**Files:**

- Create: `artifacts/research_runs/crowd_entry_v6_2_provisional_calibration_<timestamp>/inputs/microstructure_state_samples_v4.csv`
- Create: `artifacts/research_runs/crowd_entry_v6_2_provisional_calibration_<timestamp>/inputs/microstructure_markouts_v4.csv`
- Create: `artifacts/research_runs/crowd_entry_v6_2_provisional_calibration_<timestamp>/inputs/v5_signal_monte_carlo_settlements_v1.csv`
- Create: `artifacts/research_runs/crowd_entry_v6_2_provisional_calibration_<timestamp>/INPUT_SHA256.txt`

**Step 1: Create the timestamped directory**

Use a task-specific `CAL_RUN_ID` and `CAL_RUN_DIR`; do not reuse system environment variables.

**Step 2: Copy inputs in causal order**

Copy state rows first, markouts second, and v5 settlements last. The snapshot is a usable prefix; unmatched trailing markouts must be ignored by the dataset join.

**Step 3: Record hashes and row counts**

Run:

```bash
shasum -a 256 <three snapshot files>
wc -l <three snapshot files>
```

Expected: all files are non-empty and hashes are stored in `INPUT_SHA256.txt`.

**Step 4: Re-run schema validation on the copies**

Expected: zero malformed CSV rows and no missing required lifecycle columns.

### Task 3: Build the current release binary

**Files:**

- Read/build: `Cargo.toml`
- Output: `target/release/trading_system`

**Step 1: Verify formatting**

Run:

```bash
cargo fmt --check
```

Expected: exit 0.

**Step 2: Build release**

Run:

```bash
cargo build --release
```

Expected: exit 0 and a current release binary.

### Task 4: Train the isolated v6.2 candidate

**Files:**

- Create: `<run-dir>/joint_path_v6_2_candidate.json`
- Create: `<run-dir>/joint_path_v6_2_training_report.json`
- Conditionally create: `<run-dir>/joint_path_v6_2_accepted_for_research_only.json`

**Step 1: Run the existing trainer with 20,000 paths**

Run:

```bash
./target/release/trading_system crowd-entry-joint-path build \
  --states <run-dir>/inputs/microstructure_state_samples_v4.csv \
  --markouts <run-dir>/inputs/microstructure_markouts_v4.csv \
  --v5-samples <run-dir>/inputs/v5_signal_monte_carlo_settlements_v1.csv \
  --candidate-artifact <run-dir>/joint_path_v6_2_candidate.json \
  --promoted-artifact <run-dir>/joint_path_v6_2_accepted_for_research_only.json \
  --report <run-dir>/joint_path_v6_2_training_report.json \
  --paths 20000
```

Expected: the configured runtime path `artifacts/crowd_entry/joint_path_v6.json` is never passed to the command and remains unchanged.

**Step 2: Preserve failure evidence**

If the trainer rejects calibration or data readiness, keep the candidate and report. Do not lower gates or rerun with a smaller purge merely to obtain acceptance.

### Task 5: Evaluate calibration and model quality

**Files:**

- Read: `<run-dir>/joint_path_v6_2_training_report.json`
- Read: `<run-dir>/joint_path_v6_2_candidate.json`
- Create: `<run-dir>/VERIFICATION.md`

**Step 1: Verify the protocol and feature contract**

Require protocol `crowd_entry_joint_path_mc.v6.2`, frame schema `crowd_entry_joint_frame.v3`, and all 22 selected features. Reject any artifact containing the old protocol or missing a side-specific lifecycle feature.

**Step 2: Extract validation evidence**

Record:

- configured and effective fold counts;
- training/validation samples per fold;
- raw and calibrated prediction counts;
- calibration method and fitted sample count;
- raw/calibrated Brier and Log Loss;
- 0.25 Brier baseline comparison;
- same-timestamp v5 comparison availability and metrics;
- nested calibration candidate evidence and blockers;
- collection/session/volatility limitations.

**Step 3: Apply the fail-closed decision**

Calibration may be described as provisionally accepted only when both OOS Brier and OOS Log Loss improve materially, calibrated Brier beats 0.25, and the report has no acceptance blocker. Regardless of that internal state, label the artifact `research-only` because the current independent time coverage is insufficient for release.

**Step 4: Validate an internally accepted artifact**

Only if `<run-dir>/joint_path_v6_2_accepted_for_research_only.json` exists, run:

```bash
./target/release/trading_system crowd-entry-joint-path validate \
  --artifact <run-dir>/joint_path_v6_2_accepted_for_research_only.json
```

Expected: structure/runtime validation passes. If the file does not exist, record the trainer's rejection blockers instead.

### Task 6: Hand off without changing runtime behavior

**Files:**

- Read: `<run-dir>/VERIFICATION.md`
- Do not modify: `config.yaml`
- Do not overwrite: `artifacts/crowd_entry/joint_path_v6.json`

**Step 1: Confirm live data collection continued**

Recheck source file modification times and the two running research processes.

**Step 2: Report the decision**

State clearly whether the result is:

- fitted calibration rejected and Identity retained;
- provisional fitted calibration accepted internally but still research-only; or
- insufficient data to produce OOS calibration evidence.

Include the exact research directory and all blockers. Do not claim v6.2 is reliable until shadow paired-settlement gates pass.

**Step 3: Stop before runtime loading**

Loading the candidate into Crowd Entry shadow mode requires a separate explicit user decision after the report is reviewed. Paper/Live remains unchanged.

