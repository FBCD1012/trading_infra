# FBCD Breathing Sweep Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the fixed FBCD header's ANSI blink with a continuous, low-intensity left-to-right phosphor sweep while preserving the fixed log region and safe terminal restoration.

**Architecture:** Add a deterministic Bash frame renderer to the shared terminal UI, then run it in one supervised background subshell only for an active interactive dashboard. Every frame is assembled before one terminal write; existing cleanup stops the renderer before restoring terminal state, while static/non-TTY output remains unchanged.

**Tech Stack:** Bash 3.2-compatible functions, ANSI cursor positioning and 256-color SGR, Rust integration tests (`cargo test --test start_services_script`).

---

### Task 1: Specify deterministic horizontal sweep frames

**Files:**
- Modify: `tests/start_services_script.rs:1-100`

**Step 1: Replace the native-blink expectation**

Update the existing dashboard lifecycle test so it rejects `\x1b[5;` and still requires alternate-screen entry, fixed log-region setup, and complete restoration.

**Step 2: Add a failing frame-movement test**

Invoke the planned frame function twice:

```bash
source scripts/lib/terminal_ui.sh
FORCE_COLOR=1 ui_build_brand_sweep_frame 8
printf '%s\n' "$UI_SWEEP_FRAME"
FORCE_COLOR=1 ui_build_brand_sweep_frame 24
printf '%s\n' "$UI_SWEEP_FRAME"
```

In Rust, isolate the first header row between `CSI 1;1H` and `CSI 2;1H`. Find the first bright-peak style (`CSI 1;38;5;48m`) in each row and assert the second phase's peak occurs farther to the right. Also assert:

- both frames use cursor save/home/restore rather than clear-screen sequences;
- four restrained phosphor styles appear;
- the subtitle row uses the static metadata color;
- neither frame contains ANSI blink.

**Step 3: Run the focused tests and verify red**

Run: `cargo test --quiet --test start_services_script terminal_ui_`

Expected: FAIL because `ui_build_brand_sweep_frame` and `UI_SWEEP_FRAME` do not exist and the dashboard still renders `SGR 5`.

### Task 2: Implement the pure 256-color sweep renderer

**Files:**
- Modify: `scripts/lib/terminal_ui.sh:1-115`

**Step 1: Define restrained sweep constants**

Add:

```bash
UI_SWEEP_BACKGROUND="38;5;22"
UI_SWEEP_OUTER="38;5;28"
UI_SWEEP_INNER="38;5;40"
UI_SWEEP_PEAK="1;38;5;48"
UI_SWEEP_FRAME=""
```

Use a 40-column circular sweep field and 56 phases. This gives one approximately seven-second cycle at the 125 ms production interval while allowing sub-column phase movement through fixed-point integer arithmetic.

**Step 2: Implement color selection**

Add `ui_sweep_color_for_column COLUMN PHASE`. Convert the phase to a center position in tenths of a column, compute circular horizontal distance, and print:

```text
distance <= 10  -> peak
distance <= 35  -> inner
distance <= 60  -> outer
otherwise       -> background
```

**Step 3: Build a whole frame before output**

Implement `ui_build_brand_sweep_frame PHASE` with a Bash array of frame fragments:

- begin with `CSI s` to save the current log cursor;
- position each row explicitly with `CSI <row>;1H`;
- animate rows 1-5 and 7 character by character;
- leave row 6 blank;
- render row 8 once in `UI_METADATA`;
- reset style after each row;
- finish with `CSI u` to restore the log cursor;
- concatenate the array into global `UI_SWEEP_FRAME` with `printf -v`.

Do not clear lines, move the scrolling margins, print newlines, or write to stdout inside this builder.

**Step 4: Remove the blink from the intro's settled frame**

Render the final scan-reveal frame with `UI_PHOSPHOR` instead of `5;$UI_PHOSPHOR_BRIGHT`. Keep the existing initial scan reveal, alternate-screen entry, and row-10 log-region activation.

**Step 5: Run syntax and focused frame tests**

Run: `bash -n scripts/lib/terminal_ui.sh scripts/start_services.sh`

Expected: exit 0.

Run: `cargo test --quiet --test start_services_script terminal_ui_`

Expected: deterministic frame and fallback tests pass; lifecycle-start expectations added in Task 3 remain absent.

### Task 3: Supervise one continuous renderer and stop it safely

**Files:**
- Modify: `tests/start_services_script.rs:40-115`
- Modify: `scripts/lib/terminal_ui.sh:7-135`

**Step 1: Add a failing single-instance lifecycle test**

Run a forced dashboard with a short test frame interval:

```bash
source scripts/lib/terminal_ui.sh
export FORCE_COLOR=1 FBCD_FORCE_DASHBOARD=1 FBCD_SWEEP_FRAME_SEC=0.01
ui_enter_dashboard
ui_activate_log_region
ui_start_brand_sweep
first="$UI_SWEEP_PID"
ui_start_brand_sweep
second="$UI_SWEEP_PID"
sleep 0.03
ui_restore_terminal
kill -0 "$first" 2>/dev/null && state=LIVE || state=STOPPED
printf 'CHECK:%s:%s:%s\n' "$first" "$second" "$state"
```

Assert that both recorded PIDs are non-empty and equal, the final state is `STOPPED`, multiple sweep frames were emitted, alternate-screen exit occurs once, and no output contains ANSI blink.

**Step 2: Run the lifecycle test and verify red**

Run: `cargo test --quiet --test start_services_script terminal_ui_dashboard_`

Expected: FAIL because `ui_start_brand_sweep`, `UI_SWEEP_PID`, and supervised shutdown do not exist.

**Step 3: Implement start/stop helpers**

Add `UI_SWEEP_PID=""` and:

```bash
ui_start_brand_sweep() {
  [[ "$UI_DASHBOARD_ACTIVE" == "1" ]] || return 0
  if [[ -n "$UI_SWEEP_PID" ]] && kill -0 "$UI_SWEEP_PID" 2>/dev/null; then
    return 0
  fi
  (
    trap 'exit 0' INT TERM HUP
    local phase=0
    while true; do
      ui_build_brand_sweep_frame "$phase"
      printf '%s' "$UI_SWEEP_FRAME"
      phase=$(((phase + 1) % 56))
      sleep "${FBCD_SWEEP_FRAME_SEC:-0.125}"
    done
  ) &
  UI_SWEEP_PID=$!
}

ui_stop_brand_sweep() {
  if [[ -n "$UI_SWEEP_PID" ]]; then
    kill "$UI_SWEEP_PID" 2>/dev/null || true
    wait "$UI_SWEEP_PID" 2>/dev/null || true
    UI_SWEEP_PID=""
  fi
}
```

The renderer must build the frame fully before its single `printf`.

**Step 4: Wire start and cleanup ordering**

Call `ui_start_brand_sweep` immediately after `ui_activate_log_region` in `ui_brand_intro`. Call `ui_stop_brand_sweep` at the beginning of `ui_restore_terminal`, before scroll-region reset and alternate-screen exit.

If a renderer launch fails, leave the final static header visible and continue startup.

**Step 5: Run lifecycle and terminal tests**

Run: `cargo test --quiet --test start_services_script terminal_ui_`

Expected: all terminal UI tests pass without hanging or leaking a child process.

### Task 4: Verify service boundaries and complete regression coverage

**Files:**
- Verify: `scripts/start_services.sh:119-190`
- Verify: `tests/start_services_script.rs`

**Step 1: Run formatting and syntax verification**

Run: `git diff --check && cargo fmt --check && bash -n scripts/lib/terminal_ui.sh scripts/start_services.sh`

Expected: exit 0 with no output.

**Step 2: Run the complete startup integration suite**

Run: `cargo test --quiet --test start_services_script`

Expected: all startup script tests pass.

**Step 3: Run the complete Rust suite**

Run: `cargo test --quiet`

Expected: all unit and integration tests pass with no failures.

**Step 4: Inspect a deterministic frame transcript**

Run:

```bash
FORCE_COLOR=1 bash -c 'source scripts/lib/terminal_ui.sh; ui_build_brand_sweep_frame 8; printf "%s" "$UI_SWEEP_FRAME"' | od -An -tx1
```

Expected: the transcript begins with cursor save/absolute header positioning, contains the four sweep colors and static subtitle color, ends with cursor restore, and contains no `SGR 5` blink.

**Step 5: Review the final diff**

Confirm the diff only changes `scripts/lib/terminal_ui.sh` and `tests/start_services_script.rs`, with no changes to Alpha, pricing, settlement, persistence, trace, heartbeat content, or child process commands.

**Step 6: Commit the implementation**

Stage only:

```text
scripts/lib/terminal_ui.sh
tests/start_services_script.rs
```

Do not stage `output/` or `tmp/`.

Commit: `feat: animate FBCD with a breathing sweep`
