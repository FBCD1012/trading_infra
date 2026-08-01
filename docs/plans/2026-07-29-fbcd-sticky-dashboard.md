# FBCD Sticky Dashboard Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Keep the blinking FBCD wordmark fixed above normal service logs for the lifetime of an interactive top-level service session, then restore the user's original terminal screen on exit.

**Architecture:** Extend the shared Bash terminal UI with an alternate-screen lifecycle and a DEC scrolling region. The existing brand intro owns entry and header rendering, while the existing service cleanup trap owns idempotent restoration; child services continue writing ordinary stdout without knowing about the dashboard.

**Tech Stack:** Bash, ANSI/DEC terminal control sequences, Rust integration tests (`cargo test --test start_services_script`).

---

### Task 1: Specify dashboard escape and fallback behavior

**Files:**
- Modify: `tests/start_services_script.rs:3-32`

**Step 1: Write the failing dashboard lifecycle test**

Add a test that sources `scripts/lib/terminal_ui.sh`, sets `FORCE_COLOR=1`, `FBCD_FORCE_DASHBOARD=1`, and zero scan/flash delays, then calls `ui_brand_intro; ui_restore_terminal`. Assert that stdout contains, in order:

```text
\x1b[?1049h    alternate screen entry
\x1b[2J\x1b[H clear/home inside alternate screen
\x1b[5;1;38;5;48m final blinking FBCD rendering
\x1b[10;r      log scrolling region below the eight-line header and separator
\x1b[10;1H     cursor at the first log row
\x1b[r         full scrolling-region restoration
\x1b[25m       blink disabled
\x1b[?25h      cursor shown
\x1b[?1049l    original screen restored
```

Also assert that `ui_restore_terminal; ui_restore_terminal` emits the alternate-screen exit only once.

**Step 2: Strengthen fallback assertions**

Extend `terminal_ui_renders_fbcd_brand_as_static_ascii_without_motion` so `NO_COLOR=1` and redirected `FORCE_COLOR=1` output contain none of `?1049h`, `2J`, `[5;`, `[10;r`, or `?25l`. This proves color forcing alone cannot turn log capture into a terminal dashboard.

**Step 3: Run the focused tests and verify failure**

Run: `cargo test --quiet --test start_services_script terminal_ui_`

Expected: the new dashboard lifecycle test fails because alternate-screen entry, blinking final style, and scrolling margins do not exist yet; the existing static tests still pass.

### Task 2: Implement the native sticky dashboard lifecycle

**Files:**
- Modify: `scripts/lib/terminal_ui.sh:1-78`

**Step 1: Add eligibility and state**

Add an internal `UI_DASHBOARD_ACTIVE=0` flag and:

```bash
terminal_dashboard_enabled() {
  if [[ "${FBCD_FORCE_DASHBOARD:-0}" == "1" ]]; then
    return 0
  fi
  terminal_motion_enabled
}
```

The explicit force is test-only. Production still requires a real TTY, color eligibility, and a non-dumb terminal.

**Step 2: Add entry and log-region helpers**

Implement:

```bash
ui_enter_dashboard() {
  terminal_dashboard_enabled || return 1
  [[ "$UI_DASHBOARD_ACTIVE" == "1" ]] && return 0
  UI_DASHBOARD_ACTIVE=1
  printf '\033[?1049h\033[2J\033[H\033[?25l'
}

ui_activate_log_region() {
  [[ "$UI_DASHBOARD_ACTIVE" == "1" ]] || return 0
  printf '\033[10;r\033[10;1H\033[?25h'
}
```

The header occupies rows 1-8, row 9 remains a visual separator, and logs start at row 10.

**Step 3: Make restoration idempotent**

Replace the simple cursor reset with lifecycle-aware restoration:

```bash
ui_restore_terminal() {
  if [[ "$UI_DASHBOARD_ACTIVE" == "1" ]]; then
    printf '\033[r\033[25m\033[0m\033[?25h\033[?1049l'
    UI_DASHBOARD_ACTIVE=0
  elif [[ -t 1 ]]; then
    printf '\033[0m\033[?25h'
  fi
}
```

This handles normal exit, signals, and partial startup without emitting a second alternate-screen exit.

**Step 4: Integrate entry, blink, and scrolling into the brand intro**

At the start of the motion path, call `ui_enter_dashboard`. Preserve the current scan widths and timings. Render the final eight lines with the slow-blink bright style `5;${UI_PHOSPHOR_BRIGHT}`, then call `ui_activate_log_region` instead of restoring the terminal immediately.

Keep the existing static path unchanged for non-dashboard output. Do not add a redraw loop, timer, subprocess, or stdout interception.

**Step 5: Run focused tests and shell syntax checks**

Run: `bash -n scripts/lib/terminal_ui.sh scripts/start_services.sh`

Expected: exit 0.

Run: `cargo test --quiet --test start_services_script terminal_ui_`

Expected: all filtered terminal UI tests pass.

### Task 3: Lock service wiring and full regression behavior

**Files:**
- Modify: `tests/start_services_script.rs:108-130`
- Verify: `scripts/start_services.sh:119-185`

**Step 1: Add source-order assertions**

Update `startup_scripts_wire_state_logos_at_runtime_boundaries` to find the byte offsets of:

```text
trap cleanup EXIT INT TERM
ui_brand_intro
```

Assert that the trap appears first. Continue asserting that `cleanup` contains `ui_restore_terminal`, and that the brand intro remains guarded by `BTC_ALPHA_PARENT_SESSION` so nested launchers do not create a second dashboard.

**Step 2: Run the focused wiring test**

Run: `cargo test --quiet --test start_services_script startup_scripts_wire_state_logos_at_runtime_boundaries`

Expected: PASS.

**Step 3: Run the complete startup integration suite**

Run: `cargo test --quiet --test start_services_script`

Expected: all startup script tests pass.

**Step 4: Run the complete Rust suite**

Run: `cargo test --quiet`

Expected: all unit and integration tests pass with no failures.

**Step 5: Inspect a deterministic dashboard transcript**

Run:

```bash
FBCD_FORCE_DASHBOARD=1 FORCE_COLOR=1 FBCD_SCAN_DELAY_SEC=0 FBCD_FLASH_DELAY_SEC=0 bash -c 'source scripts/lib/terminal_ui.sh; ui_brand_intro; printf "LOG-LINE\\n"; ui_restore_terminal' | od -An -tx1
```

Expected: alternate-screen entry precedes the brand, scrolling-region activation precedes `LOG-LINE`, and the transcript ends with full-region reset, blink reset, cursor show, and alternate-screen exit.

**Step 6: Commit the implementation**

Stage only:

```text
scripts/lib/terminal_ui.sh
tests/start_services_script.rs
```

Do not stage `output/` or `tmp/`.

Commit: `feat: keep FBCD dashboard fixed and blinking`
