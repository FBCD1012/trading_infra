# FBCD Event Horizon Terminal Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add a pure-ASCII animated `FBCD // EVENT HORIZON` startup identity, real-state system checks, and a restrained phosphor-green runtime palette.

**Architecture:** Keep reusable terminal rendering in `scripts/lib/terminal_ui.sh`, feed it observed service states from `scripts/start_services.sh`, and update only ANSI token mappings in `src/app/display.rs`. Motion is TTY-only; captured logs and `NO_COLOR` always receive deterministic static text.

**Tech Stack:** Bash, ANSI/256-color terminal control, Rust, existing shell integration tests and Rust display tests.

---

### Task 1: Specify the static FBCD brand and palette

**Files:**
- Modify: `tests/start_services_script.rs:1-45,700-835`
- Modify: `src/app/tests/display.rs:3-45`

**Step 1: Write failing shell-output tests**

Add a test that invokes `ui_brand_intro` with `NO_COLOR=1` and asserts:

```rust
assert!(text.is_ascii());
assert!(text.contains("/ ____// __ )/ ____// __"));
assert!(text.contains("// EVENT HORIZON"));
assert!(text.contains("ALPHA + SETTLEMENT CONTROL SYSTEM"));
assert!(!text.contains('\u{1b}'));
```

Update shared-brand tests so `ui_session_header`, `ui_logo`, and `ui_banner` identify `FBCD`/`EVENT HORIZON` rather than `BTC ALPHA`.

Add forced-color assertions for 256-color phosphor (`38;5;...`), amber, and red codes while ensuring forced color in a pipe does not emit cursor-motion sequences.

**Step 2: Write failing Rust palette assertions**

Update terminal styling tests to require:

- `[保活]`, `[Poly]`, and ordinary event headers use phosphor green;
- candidates, warmup, unavailable sources, and waiting states use amber;
- both long and short executable signals use successful phosphor green;
- only actual failure/loss/stale tokens use red;
- purple, blue, and cyan basic color codes are absent from the styled sample.

**Step 3: Run tests and verify red**

Run:

```bash
cargo test --test start_services_script terminal_ui -- --nocapture
cargo test --lib app::tests::display::terminal_pulse_style_is_optional_and_preserves_content -- --nocapture
cargo test --lib app::tests::display::signal_panel_style_distinguishes_candidate_and_executable_directions -- --nocapture
```

Expected: failures because the FBCD helper and new semantic palette do not exist yet.

### Task 2: Implement the shared FBCD terminal identity

**Files:**
- Modify: `scripts/lib/terminal_ui.sh:1-170`

**Step 1: Define semantic palette helpers**

Add named palette functions/constants for:

```text
brand bright  = 1;38;5;48
brand normal  = 38;5;40
metadata      = 38;5;65
amber         = 38;5;179
danger        = 1;38;5;203
```

Route `ui_status`, `ui_service_state`, panels, session headers, and logos through these roles. Preserve `NO_COLOR`, `TERM=dumb`, and plain-text output.

**Step 2: Embed the pure-ASCII wordmark**

Add a function that emits the approved fixed lines without an external FIGlet dependency:

```text
    ______ ____  ______ ____
   / ____// __ )/ ____// __ \
  / /_   / __  / /    / / / /
 / __/  / /_/ / /___ / /_/ /
/_/    /_____/\____/ /_____/

        // EVENT HORIZON
   ALPHA + SETTLEMENT CONTROL SYSTEM
```

Update the smaller shared logos/session headers and the existing large banner to use the FBCD identity.

**Step 3: Add TTY-only scan reveal**

Implement `terminal_motion_enabled` so it requires a real output TTY even when `FORCE_COLOR=1`. `ui_brand_intro` renders static output otherwise. On a TTY it reserves only its own lines, reveals progressively from left to right, uses no full-screen clear, and settles on the complete wordmark.

Provide `ui_restore_terminal` and make the animation duration configurable for tests with a default total under roughly 1.0 second.

**Step 4: Add reusable self-check rows**

Implement `ui_self_check <index> <label> <state> <result>` with fixed ASCII dots and semantic state colors. Optional row delay applies only when motion is enabled.

**Step 5: Verify shell helpers green**

Run:

```bash
bash -n scripts/lib/terminal_ui.sh
cargo test --test start_services_script terminal_ui -- --nocapture
```

Expected: syntax succeeds and all terminal helper tests pass.

### Task 3: Wire observed startup state into the self-check

**Files:**
- Modify: `scripts/start_services.sh:90-210,350-540`
- Modify: `tests/start_services_script.rs:35-70,450-490`

**Step 1: Write failing wiring assertions**

Require `start_services.sh` to:

- call `ui_brand_intro` once for a top-level service session;
- call `ui_restore_terminal` from cleanup;
- derive feed state from the health-check path and report bypass/warming under `--no-wait`;
- retain the actual settlement state obtained by SQLite inspection;
- check that the built CLI exposes `settlement-trace`;
- verify the Alpha PID before reporting `ARMED`;
- call four `ui_self_check` rows with `MARKET FEED`, `ALPHA CORE`, `SETTLEMENT CORE`, and `TRACE SYSTEM`.

**Step 2: Run the focused wiring tests and verify red**

Run:

```bash
cargo test --test start_services_script startup_scripts_wire -- --nocapture
```

Expected: failure because the new brand and self-check wiring are absent.

**Step 3: Add real-state variables**

Keep shell variables for the observed feed, Alpha, settlement, and trace states. Set them only at the existing points that establish those facts:

- after liquidity health success or explicit no-wait bypass;
- after read-only settlement database inspection;
- after the trace command appears in binary help;
- after the strategy PID is confirmed running.

Map `ready/live` to success, `warming/wait/bypass` to amber, and `degraded/error` to danger without rewriting the service decisions themselves.

**Step 4: Render the intro and checks once**

Replace the top-level generic service header with `ui_brand_intro`. After all four states are known, emit the four self-check rows before the final service-ready message. Keep detailed liquidity, storage, settlement, and Alpha panels intact.

**Step 5: Restore terminal state on every exit**

Call `ui_restore_terminal` at the start of the existing cleanup trap. Do not add a second competing trap.

**Step 6: Verify service-script tests green**

Run:

```bash
bash -n scripts/start_services.sh
cargo test --test start_services_script -- --nocapture
```

Expected: all startup-script tests pass.

### Task 4: Apply the restrained runtime palette

**Files:**
- Modify: `src/app/display.rs:40-115`

**Step 1: Replace basic-color token mappings**

Use the same 256-color roles as the shell helper. Keep the text and token matching unchanged except for brand-neutral semantic grouping:

- normal operational headers and live/ready/pass states: phosphor green;
- candidate, wait, warmup, degraded, unavailable, and missing states: amber;
- WIN and both executable directions: bright phosphor;
- LOSS, stale, failed, and stopped/error states: danger red;
- ordinary metadata stays uncolored/default.

Do not encode short direction as an error: `[执行做空]` is green, while `[结算LOSS]` remains red.

**Step 2: Run focused display tests**

Run:

```bash
cargo test --lib app::tests::display -- --nocapture
```

Expected: all display tests pass and heartbeat text remains unchanged.

### Task 5: Verify scope and commit

**Files:**
- Modify only: `scripts/lib/terminal_ui.sh`, `scripts/start_services.sh`, `tests/start_services_script.rs`, `src/app/display.rs`, `src/app/tests/display.rs`

**Step 1: Run formatting and syntax checks**

Run:

```bash
bash -n scripts/lib/terminal_ui.sh
bash -n scripts/start_services.sh
cargo fmt --all -- --check
git diff --check
```

Expected: all exit 0.

**Step 2: Run full verification**

Run:

```bash
cargo test --quiet
```

Expected: exit 0 with no failures or warnings.

**Step 3: Confirm boundary and commit**

Review the diff to confirm there are no changes to strategy rules, data quality gates, settlement calculations, persistence, CSV schemas, or heartbeat text. Stage only the five implementation/test files and commit:

```bash
git add scripts/lib/terminal_ui.sh scripts/start_services.sh tests/start_services_script.rs src/app/display.rs src/app/tests/display.rs
git commit -m "feat: brand terminal as FBCD Event Horizon"
```

Do not stage generated `output/` or `tmp/` directories.
