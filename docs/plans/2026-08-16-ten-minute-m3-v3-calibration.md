# Ten-Minute M3 v3 Calibration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add an isolated, research-only Platt calibration candidate for the frozen `m3_distance_shadow.v2` probability without changing v2 collection, ranking, or any execution path.

**Architecture:** A new `calibration_v3` module reads settled M3 rows from the sealed v2 future-OOS state, performs chronological expanding-OOF calibration diagnostics, freezes an accepted calibrator, and maintains a separate paired future-OOS state. Thin CLI adapters expose `fit`, `init`, `update`, and `status`; every artifact remains `actionable=false`.

**Tech Stack:** Rust 2024, clap, serde/serde_json, csv, chrono, sha2, anyhow, existing durable atomic JSON storage and M2 probability metrics.

---

## Task 1: Calibrator math and immutable artifact

**Files:**

- Create: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `src/research/ten_minute_m2/mod.rs`
- Test: `tests/ten_minute_m3_v3_calibration.rs`

**Step 1: Write the failing math tests**

Add tests proving:

- identity parameters preserve an ordinary probability;
- probabilities at zero and one are clipped before logit conversion;
- non-finite parameters and a non-positive slope are rejected;
- serialized artifacts are permanently `actionable=false`.

**Step 2: Run the focused test to verify RED**

Run: `cargo test --test ten_minute_m3_v3_calibration calibrator_math`

Expected: compilation fails because the v3 calibration API does not exist.

**Step 3: Implement the minimum math API**

Define the schema/version constants, calibration parameters, immutable candidate artifact, stable sigmoid/logit helpers, artifact validation, and calibrated inference. Re-export the public API from `mod.rs`.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m3_v3_calibration calibrator_math`

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3.rs src/research/ten_minute_m2/mod.rs tests/ten_minute_m3_v3_calibration.rs
git commit -m "feat: add isolated M3 v3 calibrator"
```

## Task 2: Chronological OOF fitting and fail-closed acceptance

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_calibration.rs`

**Step 1: Write failing chronological fitting tests**

Create synthetic ordered M3 events and assert:

- each OOF fold trains only on earlier target times;
- duplicate event IDs and unordered/conflicting targets fail;
- a candidate is rejected if either Brier or Log Loss is not strictly better;
- an improving candidate produces finite positive parameters and an accepted artifact;
- fitting is deterministic for the same inputs and configuration.

**Step 2: Run the focused test to verify RED**

Run: `cargo test --test ten_minute_m3_v3_calibration chronological_oof`

Expected: fail because fitting/report types are missing.

**Step 3: Implement expanding-OOF fitting**

Add:

- `M3V3FitConfig` with explicit minimum training events, fold size, cutoff, and confidence threshold;
- a stable two-parameter Newton/IRLS Platt fit with small slope regularization;
- expanding chronological folds with fold boundary metadata;
- paired raw/calibrated OOF metrics using the same event IDs;
- explicit acceptance blockers;
- final fit through the frozen cutoff only after OOF acceptance;
- training report and artifact identity hashes.

Do not silently fall back to identity calibration when acceptance fails.

**Step 4: Run the focused tests to verify GREEN**

Run: `cargo test --test ten_minute_m3_v3_calibration chronological_oof`

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3.rs tests/ten_minute_m3_v3_calibration.rs
git commit -m "feat: fit M3 v3 with chronological OOF"
```

## Task 3: Read the sealed v2 cohort and freeze a candidate directory

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_calibration.rs`

**Step 1: Write failing source and persistence tests**

Assert that the fit workflow:

- selects only `m3_distance_shadow.v2` events;
- binds the source v2 identity and model version;
- deduplicates exact repeats but rejects conflicting duplicates;
- includes only targets at or before the requested cutoff;
- refuses a non-empty output directory;
- writes the report even when rejected, but writes the candidate artifact only when accepted;
- writes durable JSON with `actionable=false`.

**Step 2: Run the focused test to verify RED**

Run: `cargo test --test ten_minute_m3_v3_calibration fit_workflow`

Expected: fail because source loading and persistence are missing.

**Step 3: Implement source validation and atomic persistence**

Load `m2_future_oos_state_v2.json`, validate its identity, isolate the bound M3 model, build an ordered development cohort, compute source hashes, and persist the training report/candidate into the new directory using the existing durable atomic writer.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m3_v3_calibration fit_workflow`

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3.rs tests/ten_minute_m3_v3_calibration.rs
git commit -m "feat: freeze M3 v3 calibration candidate"
```

## Task 4: Isolated paired future-OOS lifecycle

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_calibration.rs`

**Step 1: Write failing lifecycle tests**

Assert:

- initialization binds artifact, source, cutoff, and requirements;
- update admits only settled M3 events strictly after cutoff;
- raw and calibrated predictions share the same event ID and label;
- replay/restart adds zero duplicates;
- CSV rows append once and state/report are atomically replaced;
- source model/version mismatches and concurrent writers fail closed;
- status loading is read-only.

**Step 2: Run the focused test to verify RED**

Run: `cargo test --test ten_minute_m3_v3_calibration future_oos_lifecycle`

Expected: fail because lifecycle APIs are missing.

**Step 3: Implement lifecycle and artifacts**

Add identity, paired event, state, update result, lock guard, CSV append, load/init/update/status helpers, and identity validation. Keep all output paths under the caller-provided v3 directory.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m3_v3_calibration future_oos_lifecycle`

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3.rs tests/ten_minute_m3_v3_calibration.rs
git commit -m "feat: add paired M3 v3 future OOS"
```

## Task 5: Paired metrics, confidence interval, and readiness gates

**Files:**

- Modify: `src/research/ten_minute_m2/calibration_v3.rs`
- Modify: `tests/ten_minute_m3_v3_calibration.rs`

**Step 1: Write failing report tests**

Cover:

- identical raw/calibrated event counts and labels;
- raw and calibrated Brier, Log Loss, AUC, ECE, intercept/slope, and high-confidence metrics;
- paired Brier and Log Loss deltas with deterministic block-bootstrap intervals;
- initial 200-event checkpoint versus formal 1,000-event validation;
- ECE, calibration, high-confidence, session, regime, and slice blockers;
- readiness can become research-validated while `actionable` remains false.

**Step 2: Run the focused test to verify RED**

Run: `cargo test --test ten_minute_m3_v3_calibration report_and_gates`

Expected: fail because paired report logic is missing.

**Step 3: Implement reports and gates**

Reuse `m2_probability_metrics` for both paired legs. Implement deterministic moving-block bootstrap for paired loss improvement and explicit blocker strings for every gate. Keep initial-checkpoint status distinct from formal validation.

**Step 4: Run the focused test to verify GREEN**

Run: `cargo test --test ten_minute_m3_v3_calibration report_and_gates`

Expected: pass.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m2/calibration_v3.rs tests/ten_minute_m3_v3_calibration.rs
git commit -m "feat: report paired M3 v3 probability quality"
```

## Task 6: Research CLI for fit/init/update/status

**Files:**

- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_m2_cli.rs`

**Step 1: Write failing parser and end-to-end CLI tests**

Add parser coverage for:

- `ten-minute-m2 calibrate-v3 fit`;
- `ten-minute-m2 calibrate-v3 init`;
- `ten-minute-m2 calibrate-v3 update`;
- `ten-minute-m2 calibrate-v3 status`.

Add one executable test proving status prints raw v2 and calibrated v3 metrics, exact cutoff, future count, blockers, and `研究专用 · 不可执行`.

**Step 2: Run CLI tests to verify RED**

Run: `cargo test --lib main::tests::parses_ten_minute_m3_v3_commands && cargo test --test ten_minute_m2_cli m3_v3`

Expected: fail because the subcommand and dispatcher do not exist.

**Step 3: Implement thin CLI adapters**

Add a nested `CalibrateV3` command enum and dispatch to module APIs. Output Chinese labels that clearly distinguish:

- historical chronological OOF diagnostics;
- frozen development cutoff;
- newly accumulated paired future OOS;
- initial checkpoint versus formal research validation;
- permanent non-actionability.

**Step 4: Run CLI tests to verify GREEN**

Run: `cargo test --lib main::tests::parses_ten_minute_m3_v3_commands && cargo test --test ten_minute_m2_cli m3_v3`

Expected: pass.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_m2_cli.rs
git commit -m "feat: expose M3 v3 calibration research CLI"
```

## Task 7: Real-data isolated dry run

**Files:**

- Create only runtime artifacts under a new ignored research directory.
- Do not modify `logs/ten_minute_m2_future_oos_v2`.

**Step 1: Locate and validate the live v2 source**

Confirm the source identity, M3 row count, last settled target, and model version. Freeze the cutoff at the latest fully settled event selected for development.

**Step 2: Run candidate fit**

Run the release binary with `ten-minute-m2 calibrate-v3 fit`, the sealed v2 source directory, an explicit cutoff, and a fresh v3 candidate directory.

Expected: either an accepted artifact with OOF Brier and Log Loss both improved, or a rejected report with no artifact and exact blockers.

**Step 3: Initialize paired future OOS only if accepted**

Run `init` into a second fresh v3 future directory. Immediately run `update` and prove that no event at or before cutoff is admitted.

**Step 4: Record the evidence**

Capture source event counts, cutoff, OOF fold counts, raw/calibrated metrics, parameters, artifact hash, future count, and blockers. Do not claim validation from development/OOF results.

## Task 8: Full regression and completion verification

**Files:**

- Modify only if verification exposes a defect.

**Step 1: Format and lint changed code**

Run: `cargo fmt --check`

Run: `cargo clippy --all-targets --all-features -- -D warnings`

Expected: pass.

**Step 2: Run focused and neighboring regression tests**

Run: `cargo test --test ten_minute_m3_v3_calibration --test ten_minute_m2_training --test ten_minute_m2_future_oos --test ten_minute_m2_cli`

Expected: pass.

**Step 3: Run the complete suite**

Run: `cargo test --all-targets --all-features`

Expected: pass.

**Step 4: Verify isolation and worktree state**

Run: `git diff --check`

Run: `git status --short`

Confirm no tracked file under existing runtime output directories changed and no executable strategy path imports the v3 module.

**Step 5: Commit final verification fixes, if any**

```bash
git add <verified-files>
git commit -m "test: verify isolated M3 v3 calibration"
```

## Release Interpretation

- Accepted OOF calibration means only that v3 is eligible to begin a new future cohort.
- At 200 new paired events, report an initial checkpoint, not release readiness.
- At 1,000 new paired events with all gates passing, mark `research_validated`; remain `actionable=false`.
- Any production/Paper/Live integration requires a separate design, review, and explicit user approval.
