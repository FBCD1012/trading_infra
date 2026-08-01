# Compact Startup And Poly Supervision Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Render the default runtime's four startup messages as a compact semantic brief, automatically supervise the Polymarket producer in standalone sessions, and distinguish a stopped directional feed from a genuine rollover.

**Architecture:** Keep formatting in Rust at the four existing lifecycle boundaries, with shared palette application through `style_terminal_pulse`. Keep process ownership in `scripts/start_services.sh`: standalone sessions launch the already-built binary as a Poly sidecar, while parent research sessions retain their existing outer owner. Correct Poly health at the research-context boundary by filtering stale checks to directional assets and using registry freshness as outage evidence.

**Tech Stack:** Rust, Bash 3.2, ANSI 256-color styling, file-backed Polymarket snapshots, Rust and script integration tests.

---

### Task 1: Specify the four-line compact startup contract

**Files:**
- Modify: `src/app/tests/display.rs:312-345`
- Modify: `src/app/tests/settlement_kernel.rs:160-185`
- Modify: `src/app/tests/helpers.rs:10-30`

**Step 1: Write failing formatter tests**

Add or update tests for four quiet-mode formatters:

```text
[RUNTIME] BTCUSDT PERPETUAL · DRY-RUN · LIQUIDITY LINKED
[SETTLEMENT] WAL/OK · pending 0 · overdue 0 · retry 0 · lanes LEGACY
[STRATEGY] LIVE 1 · PAPER 1 · RESEARCH 1 · XPA 10m · TMP aligned · POLY 2x5m
[MARKET] STREAMS ARMED · REALTIME ALPHA
```

Use data-driven counts and modes rather than requiring these exact numeric values for every fixture. Assert:

- exactly one line per formatter and no line exceeds 100 characters in the test fixture;
- the old prefixes `策略服务启动：`, `结算控制面：`, `策略模式：`, and `行情连接已启动：` are absent;
- quiet settlement output omits the repeated database path, lane-by-lane list, and trace command;
- the verbose settlement formatter still exposes full database, WAL, lane, health, and trace diagnostics.

**Step 2: Add failing semantic-color assertions**

Pass the joined four-line brief through `style_terminal_pulse(..., true)`. Assert that:

- the base begins with metadata gray-green (`38;5;65`);
- all four section labels receive restrained green;
- `LIQUIDITY LINKED`, `WAL/OK`, `LIVE`, and `STREAMS ARMED` receive bright phosphor green;
- no white foreground codes (`37`, `97`, or `38;5;15`) appear.

**Step 3: Run focused tests and verify red**

Run: `cargo test --quiet app::tests::display::quiet_startup`

Expected: FAIL because the new runtime/market/quiet-settlement formatters do not exist and the strategy formatter still emits the old long prose line.

Run: `cargo test --quiet app::tests::settlement_kernel::startup_summary`

Expected: FAIL until the quiet settlement formatter is added; the existing verbose diagnostics test remains valid.

### Task 2: Implement compact quiet formatting and muted semantic colors

**Files:**
- Modify: `src/app.rs:120-155,197-220,676-750`
- Modify: `src/app/runtime.rs:1-70`
- Modify: `src/app/display.rs:38-110`
- Modify: `src/app/tests/helpers.rs:10-30`

**Step 1: Add pure compact formatters**

Implement:

```rust
fn format_quiet_runtime_startup(config: &Config) -> String
fn format_quiet_settlement_startup_summary(app: &App) -> anyhow::Result<String>
fn format_quiet_startup_summary(app: &App) -> String
pub(super) fn format_quiet_market_startup() -> &'static str
```

The runtime line includes pair, contract type, dry/live mode, and liquidity linkage. The quiet settlement line includes `journal_mode/quick_check`, pending, overdue, retry, and an aggregate lane mode (`LEGACY`, `KERNEL`, `SHADOW`, or `MIXED`). The strategy line uses layer counts and compact XPA/TMP/Poly states rather than full rule lists. The market line is static and concise.

Keep `format_settlement_startup_summary` unchanged as the verbose/full diagnostic formatter.

**Step 2: Route all quiet startup messages through semantic styling**

At each lifecycle boundary, print:

```rust
display::style_terminal_pulse(&line, display::terminal_effects_enabled())
```

Do not print an extra line. Verbose mode keeps its current diagnostic strings.

**Step 3: Extend the restrained palette**

Teach `style_terminal_pulse` to style `[RUNTIME]`, `[SETTLEMENT]`, `[STRATEGY]`, and `[MARKET]` in restrained green and the exact healthy phrases in bright phosphor green. Keep the whole line metadata-gray-green by default and avoid generic replacements that could recolor unrelated runtime prose.

**Step 4: Run focused tests**

Run: `cargo test --quiet app::tests::display::quiet_startup`

Expected: PASS.

Run: `cargo test --quiet app::tests::settlement_kernel::startup_summary`

Expected: PASS for both compact and verbose settlement contracts.

### Task 3: Reproduce and repair false endless rollover

**Files:**
- Modify: `src/app/polymarket_context/tests.rs:1110-1170`
- Modify: `src/app/polymarket_context.rs:600-680`

**Step 1: Add the mixed-contract failing regression test**

Create a resolved registry containing:

- an expired 5-minute directional Up/Down pair ending at `300_000`;
- a future Touch or `TerminalAbove` contract ending far after `now_ms`;
- `generated_at_ms=0` to represent a stale producer.

At `now_ms=361_000`, assert that the status contains:

```text
状态=采集器停更
数据停更=
自动换期=失败
```

and does not contain `状态=等待换期`.

Also keep/add a test where the directional registry is still inside the rollover grace window and assert the compact waiting state remains.

**Step 2: Run the regression and verify red**

Run: `cargo test --quiet app::polymarket_context::tests::terminal_status_marks_mixed_registry_stopped`

Expected: FAIL because the future non-directional contract currently masks the expired directional registry.

**Step 3: Filter registry health to directional assets**

Extract or reuse one directional-asset predicate and apply it consistently to:

- active horizon discovery;
- latest relevant contract-end calculation;
- stopped-producer detection.

Read `ResolvedAssetsSnapshotV1.generated_at_ms` for registry age. Report stopped only when both the latest directional contract and the registry snapshot exceed the configured grace. Format the data age with the existing compact duration helper.

**Step 4: Run Poly context tests**

Run: `cargo test --quiet app::polymarket_context::tests::terminal_status_`

Expected: active quotes, stale quotes, true rollover, target-contract exclusion, and stopped-producer tests all pass.

### Task 4: Specify top-level Poly sidecar ownership

**Files:**
- Modify: `tests/start_services_script.rs`

**Step 1: Add failing launcher wiring assertions**

Assert that `scripts/start_services.sh`:

- defines `POLYMARKET_PID` and `POLYMARKET_REQUIRED`;
- checks configured Polymarket research/discovery inputs;
- launches `"$BIN_PATH" polymarket-probability --config "$CONFIG_PATH"` directly;
- guards ownership with `BTC_ALPHA_PARENT_SESSION`;
- never uses `cargo run` for the supervised sidecar;
- adds a `POLY FEED` self-check;
- kills and waits for the sidecar during cleanup;
- exits if a required sidecar dies in the supervision loop;
- keeps bypass behavior for disabled/unconfigured or parent-owned sessions.

**Step 2: Run the launcher test and verify red**

Run: `cargo test --quiet --test start_services_script start_services_script_supervises_poly_sidecar`

Expected: FAIL because the standalone launcher currently has no Poly PID or command.

### Task 5: Implement standalone Poly sidecar supervision

**Files:**
- Modify: `scripts/start_services.sh:1-205,500-610`

**Step 1: Add config eligibility helpers and state**

Add Bash 3.2-compatible functions equivalent to the proven checks in `start_clean_research.sh`:

```bash
polymarket_research_enabled
polymarket_assets_configured
```

Initialize:

```bash
POLYMARKET_PID=""
POLYMARKET_REQUIRED=0
POLY_CHECK_STATE="bypass"
POLY_CHECK_RESULT="BYPASSED"
```

**Step 2: Launch the already-built binary only for the top-level owner**

After `cargo build` and before the strategy heartbeat can run:

```bash
if [[ "${BTC_ALPHA_PARENT_SESSION:-0}" != "1" ]] \
  && polymarket_research_enabled \
  && polymarket_assets_configured; then
  POLYMARKET_REQUIRED=1
  RUST_LOG="$RUST_LOG" "$BIN_PATH" polymarket-probability --config "$CONFIG_PATH" &
  POLYMARKET_PID=$!
fi
```

Set the self-check state to `LIVE` when the process survives startup; use `FAILED` if it exits immediately. Parent/unconfigured sessions remain `BYPASSED`.

**Step 3: Integrate cleanup and supervision**

Stop and wait for `POLYMARKET_PID` using the same idempotent guards as the liquidity and strategy PIDs. In the main loop, if `POLYMARKET_REQUIRED=1` and the process exits, report the failure and propagate its exit status.

**Step 4: Add the Poly self-check**

Print one compact `POLY FEED` row after the existing trace self-check. Do not add another verbose panel or duplicate the research wrapper's `POLYMARKET` panel.

**Step 5: Run syntax and launcher tests**

Run: `bash -n scripts/start_services.sh scripts/start_clean_research.sh scripts/start_polymarket_probability.sh`

Expected: exit 0.

Run: `cargo test --quiet --test start_services_script`

Expected: all launcher and terminal UI tests pass.

### Task 6: Complete regression and operational verification

**Files:**
- Verify: `src/app.rs`
- Verify: `src/app/runtime.rs`
- Verify: `src/app/display.rs`
- Verify: `src/app/polymarket_context.rs`
- Verify: `scripts/start_services.sh`

**Step 1: Run formatting and diff checks**

Run: `cargo fmt --check && git diff --check`

Expected: exit 0.

**Step 2: Run all focused suites**

Run: `cargo test --quiet app::tests::display`

Run: `cargo test --quiet app::polymarket_context::tests::terminal_status_`

Run: `cargo test --quiet --test start_services_script`

Expected: all pass with zero failures.

**Step 3: Run the complete Rust suite**

Run: `cargo test --quiet`

Expected: all unit and integration tests pass.

**Step 4: Verify the live-state diagnosis without mutating it**

Before asking the user to restart, confirm the currently running old session still has only liquidity and strategy PIDs and stale Poly cache timestamps. Do not kill it automatically.

**Step 5: Review the behavior boundary**

Confirm no diff changes probability calculation, Alpha rules, pricing, settlement outcomes, trace semantics, or CSV schemas.

**Step 6: Commit the implementation**

Stage only the implementation and test files. Do not stage `output/` or `tmp/`.

Commit: `fix: supervise Poly feed and compact startup output`
