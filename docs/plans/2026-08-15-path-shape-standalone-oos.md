# Standalone Path-Shape Future OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add and start a separate, restart-safe future-OOS command for the validated raw Path-Shape structural candidate without changing the existing three-model terminal.

**Architecture:** Extend the existing PathRisk future-OOS runtime with an optional frozen structural inference identity while preserving legacy identity hashes and standard artifacts. A dedicated launcher initializes only a blocker-free Shape candidate, starts at the next ten-minute window after initialization, and reuses the current path-only lifecycle, settlement, report, and renderer in its own output directory and terminal.

**Tech Stack:** Rust, serde JSON, clap, existing PathRisk runtime and structural recipe modules, Python terminal renderer, Bash single-instance launcher, Cargo integration tests.

---

### Task 1: Freeze And Validate A Structural Shape Candidate

**Files:**
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Modify: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`
- Test: `tests/ten_minute_path_risk_future_oos.rs`

**Step 1: Write failing tests**

Add tests for a public `initialize_path_risk_structural_future_oos_at` API.
Build an immutable synthetic `PathRiskStructuralCandidateOutput`, persist it,
and assert initialization records:

```rust
assert_eq!(identity.structural_candidate_id.as_deref(), Some(&candidate.candidate_id));
assert_eq!(identity.structural_kind, Some(PathRiskVariantKind::Shape));
assert_eq!(identity.oos_start_window_ms, Some(2_000_000_400_000));
assert!(!identity.actionable);
```

Add separate rejection cases for Stable, Pooled, Shape with blockers,
`ResearchRejected`, actionable output, recipe mismatch, and an existing output
identity.

**Step 2: Verify RED**

Run:

```bash
cargo test -q --test ten_minute_path_risk_future_oos structural_candidate_initialization
```

Expected: FAIL because structural initialization and identity fields do not
exist.

**Step 3: Implement candidate loading and validation**

Add `load_path_risk_structural_candidate` beside structural persistence. It
must deserialize one candidate artifact and validate its schema-facing model,
recipe, source identity, cutoff, candidate kind, blocker/state/actionability
contract.

Extend `PathRiskRuntimeIdentity` with optional fields using both serde default
and skip-if-none so legacy JSON identity hashes remain byte-for-byte stable:

```rust
#[serde(default, skip_serializing_if = "Option::is_none")]
pub structural_candidate_id: Option<String>,
#[serde(default, skip_serializing_if = "Option::is_none")]
pub structural_kind: Option<PathRiskVariantKind>,
#[serde(default, skip_serializing_if = "Option::is_none")]
pub structural_recipe: Option<PathRiskFeatureRecipe>,
#[serde(default, skip_serializing_if = "Option::is_none")]
pub oos_start_window_ms: Option<i64>,
```

Add a separate frozen structural-candidate file constant. Implement an `_at`
initializer for deterministic tests plus a current-time wrapper. Calculate the
strict next boundary as `(now_ms.div_euclid(600_000) + 1) * 600_000`.

**Step 4: Verify GREEN and compatibility**

Run:

```bash
cargo test -q --test ten_minute_path_risk_future_oos structural_candidate_initialization
cargo test -q --test ten_minute_path_risk_future_oos
```

Expected: PASS, including existing standard PathRisk tests.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/structural_sweep.rs src/research/ten_minute_path_risk/future_oos.rs src/research/ten_minute_path_risk/mod.rs tests/ten_minute_path_risk_future_oos.rs
git commit -m "feat: freeze Path-Shape for future OOS"
```

### Task 2: Transform Shape Features During Live Prediction

**Files:**
- Modify: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `src/research/ten_minute_path_risk/structural_sweep.rs`
- Test: `tests/ten_minute_path_risk_future_oos.rs`

**Step 1: Write failing tests**

Add a synthetic structural Shape model whose coefficients require the Shape
feature count. Feed one raw twelve-feature live snapshot and assert both 120s
and 180s predictions are created. Assert the stored quantiles equal direct
`predict_path_risk_structural_candidate` results on the same raw inputs.

Add a strict boundary test: initialize during an active window, feed both that
window and the recorded next window, run `update_path_risk_future_oos_at`, and
assert only the next window can enter runtime state. Repeat update and assert
predictions remain immutable and no duplicate rows are appended.

**Step 2: Verify RED**

Run:

```bash
cargo test -q --test ten_minute_path_risk_future_oos structural_live_prediction
```

Expected: FAIL because update still loads only standard training artifacts and
passes raw features directly to the fitted model.

**Step 3: Implement one runtime inference adapter**

Introduce a private runtime inference enum containing either the legacy
`PathRiskTrainingOutput` or frozen `PathRiskStructuralCandidateOutput`.
Verify the frozen bytes against `artifact_sha256` on every load. Select the
model from either variant and, only for structural inference, call
`transform_path_risk_features` with the frozen recipe, phase, fixed raw feature
names, and raw snapshot values before `predict_path_distribution`.

Keep the public `advance_path_risk_runtime_event` API unchanged for legacy
callers. Extract a private core accepting a prediction callback and route the
filesystem updater through the frozen inference adapter.

Require `anchor.window_start_ms >= identity.oos_start_window_ms` when the new
field is present. Do not alter legacy runtime boundary behavior when it is
absent.

**Step 4: Verify GREEN and regression**

Run:

```bash
cargo test -q --test ten_minute_path_risk_future_oos structural_live_prediction
cargo test -q --test ten_minute_path_risk_future_oos
cargo test -q --test ten_minute_path_risk_structural_sweep
```

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/future_oos.rs src/research/ten_minute_path_risk/structural_sweep.rs tests/ten_minute_path_risk_future_oos.rs
git commit -m "feat: score Path-Shape in future OOS"
```

### Task 3: Add The Structural OOS CLI Operation

**Files:**
- Modify: `src/main/cli.rs`
- Modify: `src/main/dispatch.rs`
- Modify: `src/main/tests.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing parser and integration tests**

Add `ten-minute-path-risk oos init-structural` with `--candidate`, `--samples`,
`--markouts`, `--microstructure`, and `--output-dir`. Test defaults point to the
validated v2 Path-Shape candidate and a separate
`ten_minute_path_shape_oos_v1` runtime directory.

Run the binary against a synthetic candidate and CSV fixtures. Assert it
creates the frozen structural file, identity, state, prediction CSV,
settlement CSV, and report; output must contain Path-Shape, `RESEARCH ONLY`,
`NO TRADE`, and no `P(UP)`, `P(DOWN)`, majority, buy, or sell language.

**Step 2: Verify RED**

Run:

```bash
cargo test -q --bin trading_system parses_path_shape_structural_oos_init
cargo test -q --test ten_minute_path_risk_cli standalone_path_shape_oos_init
```

Expected: FAIL because `init-structural` is unknown.

**Step 3: Implement minimal CLI dispatch**

Add the subcommand without changing `oos init`, `update`, or `status`. Dispatch
to `initialize_path_risk_structural_future_oos`, print the frozen candidate
identity, start boundary, empty future counts, and the existing PathRisk OOS
status. Keep all output path-only and non-actionable.

**Step 4: Verify GREEN**

Run the commands from Step 2 and the full PathRisk CLI suite. Expected: PASS.

**Step 5: Commit**

```bash
git add src/main/cli.rs src/main/dispatch.rs src/main/tests.rs tests/ten_minute_path_risk_cli.rs
git commit -m "feat: add Path-Shape OOS initialization command"
```

### Task 4: Add The One-Command Standalone Launcher

**Files:**
- Create: `scripts/start_path_shape_oos.sh`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`
- Create: `scripts/tests/test_start_path_shape_oos.sh`
- Modify: `scripts/tests/test_ten_minute_path_risk_launcher.sh`
- Modify: `tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `tests/start_services_script.rs`

**Step 1: Write failing renderer and launcher tests**

Test that the renderer emits compact window, 120s, 180s, settlement, and
cumulative coverage lines from state plus report while excluding direction and
execution language.

Use a fake binary to assert the new launcher:

1. builds only when the binary is missing;
2. calls `oos init-structural` exactly once when identity is absent;
3. calls the existing `oos update` loop afterward;
4. skips initialization on restart;
5. uses its own output directory and lock;
6. contains no unified M2/M3 launcher or state paths;
7. forwards signals and preserves the frozen directory.

**Step 2: Verify RED**

Run:

```bash
python3 -m unittest tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_start_path_shape_oos.sh
cargo test -q --test start_services_script path_shape_oos
```

Expected: FAIL because the launcher and report rendering do not exist.

**Step 3: Implement renderer and launcher**

Extend the existing standalone PathRisk renderer with an optional `--report`
argument and deduplicated OOS coverage lines. Create the dedicated foreground
launcher with documented overrides for binary, candidate, source logs, output
directory, and interval. Initialize only if the identity is absent, then reuse
the existing standalone PathRisk loop behavior.

**Step 4: Verify GREEN and syntax**

Run the commands from Step 2 plus:

```bash
bash -n scripts/start_path_shape_oos.sh
bash -n scripts/start_ten_minute_path_risk.sh
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
```

Expected: PASS.

**Step 5: Commit**

```bash
git add scripts/start_path_shape_oos.sh scripts/lib/ten_minute_path_risk_dashboard.py scripts/tests/test_start_path_shape_oos.sh scripts/tests/test_ten_minute_path_risk_launcher.sh tests/test_ten_minute_path_risk_dashboard.py tests/start_services_script.rs
git commit -m "feat: add standalone Path-Shape OOS launcher"
```

### Task 5: Full Verification, Integration, And Production Start

**Files:**
- Modify: `docs/plans/2026-08-15-path-shape-standalone-oos-design.md`
- Create at runtime: `artifacts/research_runs/ten_minute_path_shape_oos_v1/`

**Step 1: Run focused and complete verification**

Run:

```bash
cargo fmt --check
cargo test -q --test ten_minute_path_risk_future_oos
cargo test -q --test ten_minute_path_risk_cli
cargo test -q
python3 -m unittest tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_start_path_shape_oos.sh
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
bash -n scripts/start_path_shape_oos.sh
git diff --check
```

Expected: PASS with no failures.

**Step 2: Build and initialize production OOS**

After integrating the verified branch into the main workspace, build release
and run the standalone launcher with the frozen v2 Shape candidate and active
absolute source paths. Confirm the new runtime identity uses the exact passed
candidate ID and records a start boundary strictly after initialization.

**Step 3: Start and inspect the standalone process**

Start `scripts/start_path_shape_oos.sh` in its own persistent terminal/process,
wait for one successful update cycle, and verify the process, lock, identity,
state, report, and logs. Confirm the existing M2/M3 process IDs and files are
unchanged.

**Step 4: Record exact evidence**

Append candidate ID, model version, source identity, cutoff, initialization
time, future start boundary, runtime directory, process identity, first update
result, and all verification commands to the design document.

**Step 5: Commit evidence**

```bash
git add docs/plans/2026-08-15-path-shape-standalone-oos-design.md
git commit -m "docs: record standalone Path-Shape OOS evidence"
```
