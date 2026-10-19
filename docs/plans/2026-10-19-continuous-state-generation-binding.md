# Continuous-State Generation Binding Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the continuous-state research launcher bind to the current immutable collector generation instead of forcing a stale legacy output directory.

**Architecture:** Resolve the collection generation once, before locks or child processes are opened, using the exact collector binary and producer artifact. Derive the collection and canonical evidence paths from that resolved generation while preserving an explicit operator `--collection` override.

**Tech Stack:** Python 3 standard library, Rust collector identity CLI, `unittest`, existing research-only launch scripts.

---

### Task 1: Reproduce stale default generation binding

**Files:**
- Modify: `scripts/tests/test_continuous_state_launcher.py`

**Step 1: Write the failing test**

Add a fake collector that returns a stable generation key for
`--print-collection-generation-key`. Launch without `--collection` and assert
that the source, evidence sidecar, and OOS all receive paths below that exact
generation directory. Also assert the legacy v3 directory is absent from child
arguments.

**Step 2: Run the focused test and verify RED**

Run:

```bash
python3 -m unittest scripts.tests.test_continuous_state_launcher.ContinuousStateLauncherTest.test_default_collection_binds_current_generation
```

Expected: FAIL because the launcher still binds
`logs/continuous_depth_collection_v3/continuous_depth`.

### Task 2: Resolve the default collection generation before startup

**Files:**
- Modify: `scripts/lib/continuous_state_launcher.py`
- Modify: `scripts/tests/test_continuous_state_launcher.py`

**Step 1: Implement the minimum resolver**

- Change the parser default for `--collection` to `None`.
- Add `--collection-generation-root`, defaulting to
  `logs/continuous_depth_collection_generations`.
- If no explicit collection was supplied, invoke the collector with the exact
  producer artifact and `--print-collection-generation-key`.
- Validate the key against `model-[0-9a-f]{64}-build-[0-9a-f]{64}`.
- Set `args.collection` to
  `<generation-root>/<key>/continuous_depth` before derived evidence paths,
  locks, ownership checks, or children are created.
- Preserve an explicit `--collection` exactly.

**Step 2: Run the focused test and verify GREEN**

Run the focused command from Task 1.

Expected: PASS.

**Step 3: Add failure and override coverage**

Add tests proving an invalid generation key fails before child startup and an
explicit collection directory is not redirected.

**Step 4: Run all launcher tests**

```bash
python3 -m unittest scripts.tests.test_continuous_state_launcher
```

Expected: all tests pass.

### Task 3: Verify the operator path without changing live data

**Files:**
- Verify: `scripts/start_continuous_state_oos_live.sh`
- Verify: `target/release/fixed_joint_probability_oos`

**Step 1: Run syntax and help checks**

```bash
python3 -m py_compile scripts/lib/continuous_state_launcher.py
bash -n scripts/start_continuous_state_oos_live.sh
```

Expected: both pass.

**Step 2: Print and compare the resolved generation**

Run the collector identity command and confirm the launcher's resolved default
matches the same model/build key. Do not start a collector in this step.

**Step 3: Run a bounded research-only live smoke test**

Start the operator launcher, observe source readiness, canonical inbox creation,
sidecar consumption, and the explicit 20-minute warm-up state. Stop it once the
pipeline proves movement; verify one Ctrl-C drains only owned children and leaves
old generations untouched.

**Step 4: Report evidence**

Report the resolved generation, process ownership, inbox/sidecar counters,
warm-up state, shutdown result, and any remaining blocker. Do not promote a
model or rewrite historical samples.
