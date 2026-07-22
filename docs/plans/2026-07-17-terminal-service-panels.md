# Terminal Service Panels Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Render a single research-session header and compact Liquidity, Alpha, Polymarket, and Storage panels without changing runtime behavior.

**Architecture:** Add presentation-only panel primitives to the shared Bash terminal UI helper, then migrate the clean research and service launchers to compose those primitives. Child launchers detect the parent session and avoid duplicate banners; plain-text and non-TTY output retain deterministic ASCII rendering.

**Tech Stack:** Bash 3-compatible shell helpers, Rust integration tests invoking Bash, Cargo test/build verification.

---

### Task 1: Shared Panel Primitives

**Files:**
- Modify: `scripts/lib/terminal_ui.sh`
- Test: `tests/start_services_script.rs`

**Step 1: Write failing renderer tests**

Add tests that source `terminal_ui.sh` and assert:

```rust
let output = run_shell(
    "source scripts/lib/terminal_ui.sh; NO_COLOR=1 ui_panel LIQUIDITY ready '127.0.0.1:8787' 'price 62841.6' 'depth warming'",
);
assert!(output.contains("+-- LIQUIDITY"));
assert!(output.contains("READY"));
assert!(output.contains("depth warming"));
```

Also cover `ui_session_header`, repository-relative path formatting, and
`TERM=dumb` ASCII fallback.

**Step 2: Run the focused tests and confirm failure**

Run:

```bash
cargo test --test start_services_script terminal_ui_renders_service_panel -- --exact
```

Expected: FAIL because `ui_panel` does not exist.

**Step 3: Implement minimal shared helpers**

Add Bash 3-compatible functions:

```bash
ui_session_header() { ... }
ui_panel() { ... }
ui_service_state() { ... }
ui_repo_path() { ... }
```

Use stable ASCII borders for captured/non-color output and Unicode borders only
for an interactive capable terminal. Do not depend on associative arrays,
external formatting packages, or cursor-control redraws.

**Step 4: Run focused tests**

Run:

```bash
cargo test --test start_services_script terminal_ui_
```

Expected: all terminal UI tests PASS.

### Task 2: Compose One Startup Dashboard

**Files:**
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/start_services.sh`
- Modify: `scripts/start_polymarket_probability.sh`
- Test: `tests/start_services_script.rs`
- Test: `tests/polymarket_probability_script.rs`

**Step 1: Write failing launcher structure tests**

Assert that the clean launcher exports a parent-session flag and that the
launchers use these panels exactly once:

```text
LIQUIDITY
ALPHA
POLYMARKET
STORAGE
```

Assert that child launchers suppress `ui_logo startup`, `ui_logo research`,
`ui_logo warmup`, and `ui_logo ready` when the parent session flag is set.

**Step 2: Run focused tests and confirm failure**

Run:

```bash
cargo test --test start_services_script clean_research_launcher_renders_service_panels
cargo test --test polymarket_probability_script polymarket_child_avoids_duplicate_banner
```

Expected: FAIL because current launchers emit repeated logos.

**Step 3: Migrate launcher output**

- `start_clean_research.sh` renders one session header and the initial
  Polymarket/Storage configuration panels.
- `start_services.sh` renders Liquidity readiness, Alpha runtime, and Storage
  counters as panels.
- `start_polymarket_probability.sh` prints a standalone header only when no
  parent session flag is present.
- Long paths move to dedicated rows and are repository-relative.
- Service processes, arguments, traps, health checks, and ordering remain
  unchanged.

**Step 4: Run launcher tests**

Run:

```bash
cargo test --test start_services_script
cargo test --test polymarket_probability_script
```

Expected: all launcher tests PASS.

### Task 3: Logging Noise And Regression Verification

**Files:**
- Modify only if required: `scripts/start_strategy_display.sh`
- Test: `tests/start_services_script.rs`

**Step 1: Add an output-policy regression test**

Verify normal startup does not print repeated large logos and that WARN/ERROR
filtering behavior remains unchanged.

**Step 2: Run shell syntax checks**

Run:

```bash
bash -n scripts/lib/terminal_ui.sh
bash -n scripts/start_clean_research.sh
bash -n scripts/start_services.sh
bash -n scripts/start_polymarket_probability.sh
```

Expected: no output and exit code 0.

**Step 3: Run complete verification**

Run:

```bash
cargo test
cargo fmt --all -- --check
git diff --check
cargo build --release
```

Expected: tests and formatting pass, no whitespace errors, and the release build
completes successfully.

**Step 4: Manually inspect representative output**

Run panel helpers with `NO_COLOR=1` and `FORCE_COLOR=1`, and confirm that long
paths wrap onto their own rows without splitting words or changing service
state.
