# Path-Shape Coverage Settlement V2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Persist self-contained Path-Shape coverage settlements and replace misleading terminal `HIT/MISS` language with explicit P80 coverage terminology.

**Architecture:** Keep the existing v1 prediction and settlement CSV files unchanged. Add a new append-only v2 coverage settlement CSV derived from each runtime event's frozen prediction plus realized settlement, make updates automatically create and backfill that file for existing runtimes, and translate the same coverage semantics into compact Chinese terminal output.

**Tech Stack:** Rust, serde/CSV-compatible text persistence, Python 3 standard library, `unittest`, Cargo integration tests, Bash launcher tests.

---

### Task 1: Add The Self-Contained V2 Coverage Settlement File

**Files:**
- Modify: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `src/research/ten_minute_path_risk/mod.rs`

**Step 1: Write a failing Rust unit test**

Add a private test module in `future_oos.rs` that constructs a settled runtime event with frozen upper/lower P50/P80/P95 values and calls the new v2 append function. Assert that the generated row contains:

```text
ten-minute-path-risk-coverage-settlement.v2
within_p80
none
within_p50
coverage_not_accuracy
false
```

Also assert the row contains the model version, observation price, all six frozen excursion quantiles, actual excursions, offsets, and first material side.

**Step 2: Run the focused test to verify RED**

Run:

```bash
cargo test --test ten_minute_path_risk_future_oos coverage_settlement
```

If the test is private to the module, run:

```bash
cargo test coverage_settlement_v2
```

Expected: FAIL because the v2 file constant and append function do not exist.

**Step 3: Implement the minimal v2 persistence**

In `future_oos.rs`:

- add public file constant `PATH_RISK_COVERAGE_SETTLEMENTS_FILE`;
- add schema constant `ten-minute-path-risk-coverage-settlement.v2` and a fixed header;
- add stable helpers for `within_p50`, `within_p80`, `within_p95`, `outside_p95`;
- add stable P80 status and breach-side helpers;
- write one row only when both a frozen prediction and a real settlement exist;
- set `interpretation=coverage_not_accuracy` and `actionable=false` literally;
- use `window_id + phase` as the append idempotency key.

Export the file constant from `mod.rs`.

**Step 4: Run the focused test to verify GREEN**

Run the exact focused test from Step 2.

Expected: PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/future_oos.rs src/research/ten_minute_path_risk/mod.rs
git commit -m "feat: persist Path-Shape coverage settlements"
```

### Task 2: Preserve V1 And Backfill Existing Runtimes Idempotently

**Files:**
- Modify: `src/research/ten_minute_path_risk/future_oos.rs`
- Modify: `tests/ten_minute_path_risk_cli.rs`

**Step 1: Write failing migration and initialization tests**

Extend the Rust unit test to call the v2 append function twice and require exactly one row per `window_id + phase`. Start without a v2 file to reproduce an existing runtime and assert the function creates the file automatically.

Extend `standalone_oos_init_creates_separate_restart_safe_runtime` to require both:

```rust
PATH_RISK_SETTLEMENTS_FILE
PATH_RISK_COVERAGE_SETTLEMENTS_FILE
```

The test must still assert the v1 file exists unchanged.

**Step 2: Run tests to verify RED**

Run:

```bash
cargo test -q --test ten_minute_path_risk_cli standalone_oos_init_creates_separate_restart_safe_runtime
cargo test coverage_settlement_v2
```

Expected: FAIL because initialization/update migration does not yet create v2 and repeated writes are not yet proven idempotent.

**Step 3: Implement initialization and automatic backfill**

- initialize v2 in both standard and structural OOS initialization paths;
- in every future-OOS update, ensure the v2 file exists with the exact expected header;
- after v1 append, scan all persisted runtime events and append any missing settled phases to v2;
- reject a pre-existing v2 file with a mismatched header instead of silently corrupting it;
- leave v1 schema and append behavior untouched.

**Step 4: Run focused tests to verify GREEN**

Run both commands from Step 2 plus:

```bash
cargo test -q --test ten_minute_path_risk_future_oos
```

Expected: all PASS.

**Step 5: Commit**

```bash
git add src/research/ten_minute_path_risk/future_oos.rs tests/ten_minute_path_risk_cli.rs
git commit -m "fix: backfill Path-Shape coverage audit rows"
```

### Task 3: Replace Misleading Terminal HIT/MISS Language

**Files:**
- Modify: `scripts/tests/test_ten_minute_path_risk_dashboard.py`
- Modify: `scripts/lib/ten_minute_path_risk_dashboard.py`

**Step 1: Write failing Python tests**

Change the expected settlement contract to:

```text
[路径覆盖结算] 120秒=P80内 | 实际上/下=8.00/5.00bps | 分档=P80内/P80内
```

Add fixtures asserting:

- upper-only breach produces `突破P80(上)`;
- lower-only breach produces `突破P80(下)`;
- both-side breach produces `突破P80(上/下)`;
- no settlement output contains `HIT` or `MISS`;
- not-evaluable phase text remains explicit.

**Step 2: Run tests to verify RED**

Run:

```bash
python3 scripts/tests/test_ten_minute_path_risk_dashboard.py
```

Expected: FAIL because the renderer still emits `[路径结果结算]`, `HIT/MISS`, and `覆盖=`.

**Step 3: Implement the minimal renderer change**

- replace `_p80_verdict` with a side-aware coverage label helper;
- rename the header to `[路径覆盖结算]`;
- render `P80内`, `突破P80(上)`, `突破P80(下)`, or `突破P80(上/下)`;
- rename `覆盖=` to `分档=`;
- keep prediction, heartbeat, cursor, actual excursion, and not-evaluable behavior unchanged.

**Step 4: Run tests to verify GREEN**

Run the command from Step 2.

Expected: all Python tests PASS.

**Step 5: Commit**

```bash
git add scripts/lib/ten_minute_path_risk_dashboard.py scripts/tests/test_ten_minute_path_risk_dashboard.py
git commit -m "fix: label Path-Shape settlements as coverage"
```

### Task 4: Verify, Integrate, And Backfill The Live Path-Shape Runtime

**Files:**
- Verify: `scripts/start_path_shape_oos.sh`
- Verify: `scripts/start_ten_minute_path_risk.sh`
- Verify: `tests/start_services_script.rs`
- Runtime output: `artifacts/research_runs/ten_minute_path_shape_oos_v1/path_risk_coverage_settlements_v2.csv`

**Step 1: Run focused display, launcher, and PathRisk tests**

```bash
python3 scripts/tests/test_ten_minute_path_risk_dashboard.py
bash scripts/tests/test_ten_minute_path_risk_launcher.sh
bash scripts/tests/test_start_path_shape_oos.sh
cargo test -q --test ten_minute_path_risk_future_oos
cargo test -q --test ten_minute_path_risk_cli
cargo test -q --test start_services_script path_shape_oos_launcher_is_separate_from_directional_models
```

Expected: all PASS.

**Step 2: Run full verification**

```bash
cargo fmt --check
cargo test -q
git diff --check
```

Expected: zero failures and no whitespace errors.

**Step 3: Integrate without touching unrelated artifacts**

Fast-forward the main working branch to the verified feature branch. Preserve all existing untracked artifacts and do not stop or modify M2/M3.

**Step 4: Build the dedicated Path-Shape release binary**

Build using the dedicated target directory so the shared M2/M3 release binary remains untouched:

```bash
CARGO_TARGET_DIR=target/path-shape-release cargo build --release
```

Expected: `target/path-shape-release/release/trading_system` is updated successfully.

**Step 5: Trigger one safe Path-Shape update and verify backfill**

Allow the existing five-second launcher to invoke the updated dedicated binary, or run one update only if no launcher owns the lock. Verify:

- v2 file exists with the exact header;
- historical settled phases were backfilled once;
- v2 row count equals the number of runtime phases having both prediction and settlement;
- a second update does not duplicate rows;
- latest row says `coverage_not_accuracy` and `false`;
- new terminal output contains `[路径覆盖结算]` and no `HIT/MISS`.

**Step 6: Final report**

Report the v1/v2 file behavior, backfilled row count, test evidence, live process status, and explicitly state that model inference, path calculation, and M2/M3 strategy behavior did not change.
