# M4 Fixed-Window Future OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a standalone, restart-safe future-OOS recorder for the frozen M4 dual-head blended v3 model under the original `T0 -> T0+600s` settlement protocol.

**Architecture:** A new `research::ten_minute_m4::future_oos` module freezes and validates the dual-head artifact, consumes the existing causal M2/M3 live-shadow state, scores only predictions after an immutable OOS start boundary, and atomically persists events/state/report. Thin CLI adapters expose init/update/status, while a shell launcher provides the long-running polling loop without owning the upstream data service.

**Tech Stack:** Rust, serde/serde_json, csv, SHA-256, clap, existing M4 dual-head prediction and probability metrics, Bash launcher tests.

---

### Task 1: Freeze the future-OOS identity

**Files:**
- Create: `src/research/ten_minute_m4/future_oos.rs`
- Modify: `src/research/ten_minute_m4/mod.rs`
- Create: `tests/ten_minute_m4_future_oos.rs`

**Step 1: Write the failing initialization tests**

Add tests requiring `initialize_m4_future_oos_at` to validate and copy a dual-head
v3 model, bind the M2 live-shadow identity, store `oos_start_ms`, create empty
state/events/report artifacts, set `actionable=false`, and reject non-empty outputs.

**Step 2: Run the tests and verify RED**

Run: `cargo test --test ten_minute_m4_future_oos initialization_ -- --nocapture`

Expected: compilation failure because the future-OOS API does not exist.

**Step 3: Implement the minimal identity lifecycle**

Define versioned identity/state/report structs and constants, validate the source
model using `validate_m4_dual_head_model`, copy it to `model/`, bind model artifact
and byte hashes, bind the exact v3 feature-ledger header, and atomically persist the
initial artifacts.

**Step 4: Run the focused tests and verify GREEN**

Run: `cargo test --test ten_minute_m4_future_oos initialization_ -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4 tests/ten_minute_m4_future_oos.rs
git commit -m "feat: freeze M4 future OOS identity"
```

### Task 2: Ingest future rows and freeze predictions

**Files:**
- Modify: `src/research/ten_minute_m4/future_oos.rs`
- Modify: `tests/ten_minute_m4_future_oos.rs`

**Step 1: Write failing ingestion tests**

Require the updater to ignore rows at or before `oos_start_ms`, dispatch M2 rows to
the Z+momentum head and M3 rows to the distance head, persist the probability before
settlement, and remain idempotent across repeated updates and restarts.

**Step 2: Run the tests and verify RED**

Run: `cargo test --test ten_minute_m4_future_oos update_ -- --nocapture`

Expected: failure because update logic is absent.

**Step 3: Implement strict ledger parsing and scoring**

Load the exact M2 live-shadow v1 state, validate identity/timestamps/numerics/actionable,
derive M2 inputs from the momentum candidate and M3 inputs from the distance candidate, call
`predict_m4_dual_head_probability`, and persist deterministically keyed prediction
rows. Reject conflicting duplicate keys, model/hash changes, and invalid target
windows.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test --test ten_minute_m4_future_oos update_ -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/future_oos.rs tests/ten_minute_m4_future_oos.rs
git commit -m "feat: record frozen M4 OOS predictions"
```

### Task 3: Settle rows and report probability quality

**Files:**
- Modify: `src/research/ten_minute_m4/future_oos.rs`
- Modify: `tests/ten_minute_m4_future_oos.rs`

**Step 1: Write failing settlement and metric tests**

Require actual labels to settle existing predictions without changing their stored
probabilities. Verify combined event weighting, per-head metrics, pending counts,
paired-event counts, Brier, Log Loss, AUC, ECE, and high-confidence error rate.
Require conflicting phase labels to fail closed.

**Step 2: Run the tests and verify RED**

Run: `cargo test --test ten_minute_m4_future_oos settlement_ metrics_ -- --nocapture`

Expected: metric/report assertions fail.

**Step 3: Implement settlement and reporting**

Project updated ledger labels onto matching prediction keys, use the existing M4
diagnostic implementation with per-event weights, write the deterministic CSV plus
atomic state/report JSON, and expose read-only load/validate functions.

**Step 4: Run focused tests and verify GREEN**

Run: `cargo test --test ten_minute_m4_future_oos -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_m4/future_oos.rs tests/ten_minute_m4_future_oos.rs
git commit -m "feat: settle and score M4 future OOS"
```

### Task 4: Expose the M4 OOS CLI

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `src/main.rs`
- Modify: `tests/ten_minute_m4_cli.rs`

**Step 1: Write failing parser and process tests**

Require:

```text
ten-minute-m4 oos init --source-dir ... --model ... --output-dir ...
ten-minute-m4 oos update --output-dir ...
ten-minute-m4 oos status --output-dir ...
```

Assert status is read-only and output includes fixed-window protocol, model hash,
future-only count, pending/settled counts, overall/M2/M3 metrics, data health,
`RESEARCH ONLY`, `NO TRADE`, and `actionable=false`.

**Step 2: Run tests and verify RED**

Run: `cargo test --test ten_minute_m4_cli --bin trading_system ten_minute_m4 -- --nocapture`

Expected: CLI rejects the `oos` subcommand.

**Step 3: Implement thin CLI adapters**

Add `TenMinuteM4Command::Oos` and `TenMinuteM4OosCommand`, dispatch directly to the
future-OOS module, and keep formatting separate from model logic.

**Step 4: Run tests and verify GREEN**

Run: `cargo test --test ten_minute_m4_cli --bin trading_system ten_minute_m4 -- --nocapture`

Expected: PASS, while retired Post-Pair commands remain absent.

**Step 5: Commit**

```bash
git add src/main.rs src/main tests/ten_minute_m4_cli.rs
git commit -m "feat: expose M4 fixed-window OOS CLI"
```

### Task 5: Add the long-running launcher

**Files:**
- Create: `scripts/start_ten_minute_m4_future_oos.sh`
- Create: `scripts/tests/test_ten_minute_m4_future_oos_launcher.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing launcher contract tests**

Require release-binary use, explicit current model/source/output defaults, init only
when state is absent, update/status polling, positive interval validation, no build
inside the loop, clean INT/TERM handling, and no reference to Post-Pair.

**Step 2: Run tests and verify RED**

Run: `cargo test --test start_services_script m4_future_oos -- --nocapture`

Expected: failure because the launcher is missing.

**Step 3: Implement the launcher**

Create the fail-closed Bash supervisor with `--binary`, `--source-dir`, `--model`,
`--output-dir`, `--interval-sec`, and `--once` options.

**Step 4: Run syntax and contract tests**

Run: `bash -n scripts/start_ten_minute_m4_future_oos.sh`

Run: `cargo test --test start_services_script m4_future_oos -- --nocapture`

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_ten_minute_m4_future_oos.sh scripts/tests/test_ten_minute_m4_future_oos_launcher.sh tests/start_services_script.rs
git commit -m "feat: launch M4 future OOS recorder"
```

### Task 6: Verify against the real frozen artifact

**Files:**
- Runtime-only: `logs/ten_minute_m4_future_oos_v1/`
- Modify: `docs/research/2026-08-17-m4-fixed-window-future-oos-start.md`

**Step 1: Build the release binary**

Run: `cargo build --release`

Expected: PASS and the current binary exposes `ten-minute-m4 oos --help`.

**Step 2: Ensure the upstream live shadow exists**

Run the existing M2/M3 live-shadow updater once with the rebuilt binary. Verify
`logs/ten_minute_m2_future_oos_v2/m2_live_shadow_state_v1.json` has the exact
schema and causal feature values. Do not reset or rewrite existing M2/M3 OOS evidence.

**Step 3: Initialize M4 future OOS once**

Run the new launcher with `--once`, the blended v3 model, and the live source
directory. Verify the frozen copy/hash, zero historical backfill, and research-only
status.

**Step 4: Record the evidence**

Document the exact command, hashes, OOS start boundary, initial counts, output
paths, and upstream freshness. Do not claim predictive quality before settlements.

**Step 5: Commit**

```bash
git add docs/research/2026-08-17-m4-fixed-window-future-oos-start.md
git commit -m "docs: record M4 future OOS start validation"
```

### Task 7: Complete regression and integration

**Files:**
- Modify only files required by failures found in this task.

**Step 1: Run focused regression**

Run: `cargo test --test ten_minute_m4_future_oos --test ten_minute_m4_cli --test ten_minute_m4_dual_head_model --test ten_minute_m4_dual_head_training --test ten_minute_m2_future_oos --test start_services_script`

Expected: PASS.

**Step 2: Run format and complete regression**

Run: `cargo fmt --all --check`

Run: `cargo test --all-targets --quiet`

Expected: PASS with only the existing explicitly ignored research tests.

**Step 3: Verify the diff and working tree**

Run: `git diff --check main...HEAD`

Run: `git status --short`

Expected: no formatting errors and no uncommitted tracked changes.

**Step 4: Review operational safety**

Confirm that no Alpha, live trading, paper strategy, M2/M3 model, Post-Pair, or
settlement behavior changed. Confirm the new runtime is isolated and non-actionable.

**Step 5: Commit any verification-only fixes**

Commit only if this task required a tracked correction.
