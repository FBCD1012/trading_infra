# Single-Writer Terminal Renderer Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Preserve the continuous FBCD breathing sweep while ensuring that runtime output can never overwrite the fixed brand header.

**Architecture:** Interactive top-level service launches re-exec under a Python renderer before any UI is printed. The launcher and all descendants write to one pipe; the renderer is the only TTY writer and serializes complete log lines between header animation frames. Redirected, parent-owned, and unsupported sessions retain a safe plain-text path.

**Tech Stack:** Bash 3.2, Python 3 standard library, ANSI terminal control, Rust launcher integration tests, Python `unittest`.

---

### Task 1: Specify serialized terminal rendering

**Files:**
- Create: `tests/test_terminal_dashboard.py`
- Create: `scripts/lib/terminal_dashboard.py`

**Step 1: Write the failing line-buffer test**

Import `LineBuffer` from `scripts/lib/terminal_dashboard.py`. Feed fragmented
chunks that split both a normal runtime line and an ANSI escape sequence. Assert
that no record is returned until a newline arrives and that the returned records
are complete and ordered.

**Step 2: Write the failing single-writer ordering test**

Import `DashboardWriter`, write one brand frame, one `[MARKET]` record, and a
second frame into an in-memory binary stream. Assert that the runtime record is
outside every cursor-save/cursor-restore frame range.

**Step 3: Run the tests and verify red**

Run:

```bash
python3 -m unittest tests/test_terminal_dashboard.py
```

Expected: FAIL because the renderer module and its public test seams do not
exist.

### Task 2: Implement the renderer core

**Files:**
- Create: `scripts/lib/terminal_dashboard.py`
- Test: `tests/test_terminal_dashboard.py`

**Step 1: Implement `LineBuffer`**

Buffer arbitrary byte chunks and expose only newline-terminated records. Keep a
final `flush()` method for a child that exits with a partial last line.

**Step 2: Implement `DashboardWriter`**

Provide methods to:

- enter the alternate screen and reserve rows 10 through terminal height for
  logs;
- build and write one left-to-right FBCD sweep frame;
- write one complete child record in the log region;
- restore the full scroll region, attributes, cursor, and original screen.

Each frame must be emitted as one serialized writer operation bounded by ANSI
cursor-save and cursor-restore sequences. Only `DashboardWriter` receives the
TTY stream.

**Step 3: Run the core tests and verify green**

Run:

```bash
python3 -m unittest tests/test_terminal_dashboard.py
```

Expected: PASS.

### Task 3: Specify real child-process ownership and cleanup

**Files:**
- Modify: `tests/test_terminal_dashboard.py`
- Modify: `scripts/lib/terminal_dashboard.py`

**Step 1: Add a failing synthetic-child integration test**

Run a short Python child through the renderer. The child emits fragmented
startup, Poly, market, and heartbeat lines. Assert that all records are present,
ordered, and outside animation-frame boundaries, and that the renderer returns
the child's exit status.

**Step 2: Add a failing terminal-restore test**

Assert that normal completion emits exactly one restore suffix containing full
scroll-region reset, visible cursor, reset attributes, and alternate-screen
exit.

**Step 3: Verify red**

Run the Python suite. Expected: FAIL because command execution and lifecycle
handling are not implemented.

**Step 4: Implement command lifecycle**

Use `subprocess.Popen(..., stdout=PIPE, stderr=STDOUT, start_new_session=True)`
and `selectors` to interleave complete records with timed animation frames in
one event loop. Forward `SIGINT`, `SIGTERM`, and `SIGHUP` to the child process
group. Flush the last partial record, restore the terminal in `finally`, and
return the child exit status unchanged.

**Step 5: Verify green**

Run the Python suite. Expected: PASS.

### Task 4: Specify launcher ownership and safe fallback

**Files:**
- Modify: `tests/start_services_script.rs`
- Modify: `scripts/start_services.sh`
- Modify: `scripts/lib/terminal_ui.sh`

**Step 1: Add failing launcher assertions**

Assert that `start_services.sh`:

- preserves the original arguments;
- checks interactive dashboard eligibility before any UI output;
- invokes `python3 scripts/lib/terminal_dashboard.py -- ...`;
- uses `FBCD_DASHBOARD_CHILD` to prevent recursive wrapping;
- skips `ui_brand_intro` inside the rendered child;
- falls back with `FBCD_DISABLE_DASHBOARD=1` when Python/helper availability
  checks fail.

Assert that `terminal_dashboard_enabled` rejects
`FBCD_DISABLE_DASHBOARD=1`, and that the legacy `ui_brand_intro` no longer
starts an asynchronous sweep writer.

**Step 2: Run the focused launcher test and verify red**

Run:

```bash
cargo test --quiet --test start_services_script terminal_dashboard
```

Expected: FAIL because the launcher has not been wrapped.

### Task 5: Integrate the renderer at the process boundary

**Files:**
- Modify: `scripts/start_services.sh`
- Modify: `scripts/lib/terminal_ui.sh`
- Modify: `tests/start_services_script.rs`

**Step 1: Add the top-level re-exec guard**

Before argument parsing or UI output, preserve `"$@"`. When the session is an
eligible top-level TTY and `FBCD_DASHBOARD_CHILD != 1`, exec the Python renderer
with the current script and original arguments as its child command.

**Step 2: Add safe fallback behavior**

If Python or the helper is unavailable, export `FBCD_DISABLE_DASHBOARD=1` and
continue with the plain/static UI. Teach `terminal_dashboard_enabled` to honor
that variable.

**Step 3: Remove the legacy concurrent writer from production flow**

Skip `ui_brand_intro` for `FBCD_DASHBOARD_CHILD=1`. Change direct
`ui_brand_intro` to finish its one-time scan without starting the old background
sweep process. The Python renderer is the only owner of continuous animation.

**Step 4: Run syntax and focused tests**

Run:

```bash
bash -n scripts/start_services.sh scripts/lib/terminal_ui.sh
python3 -m unittest tests/test_terminal_dashboard.py
cargo test --quiet --test start_services_script
```

Expected: PASS.

### Task 6: Complete regression and operational verification

**Files:**
- Verify: `scripts/lib/terminal_dashboard.py`
- Verify: `scripts/lib/terminal_ui.sh`
- Verify: `scripts/start_services.sh`

**Step 1: Run formatting and diff checks**

Run:

```bash
python3 -m py_compile scripts/lib/terminal_dashboard.py
cargo fmt --check
git diff --check
```

Expected: exit 0.

**Step 2: Run all focused tests**

Run:

```bash
python3 -m unittest tests/test_terminal_dashboard.py
cargo test --quiet --test start_services_script
```

Expected: all tests pass with zero failures.

**Step 3: Run the complete Rust suite**

Run:

```bash
cargo test --quiet
```

Expected: all test targets pass.

**Step 4: Perform a bounded pseudo-terminal smoke test**

Launch the renderer with a synthetic command under a pseudo-terminal, allow
several animation frames and runtime lines, then exit normally. Inspect the
captured byte stream to confirm that each runtime marker appears outside saved
brand-frame regions and that the terminal restore suffix is present.

**Step 5: Commit the implementation**

Stage only the renderer, terminal UI, launcher, and their tests. Do not stage
`output/` or `tmp/`.

```bash
git commit -m "fix: serialize animated terminal output"
```
