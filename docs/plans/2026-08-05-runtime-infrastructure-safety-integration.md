# Runtime Infrastructure Safety Integration Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Make the pending native archive and graceful-shutdown infrastructure safe to commit, split it into three reviewable commits, and integrate those commits onto the latest `main`.

**Architecture:** The archive preflight fails closed whenever any sibling `trading_system` runtime is active, regardless of its current working directory. Runtime owners retain direct-child signal ownership, but their nested grace budgets are long enough for the Rust recorder and storage-maintenance drain contract. Generated document artifacts remain outside Git, and the completed changes are cherry-picked onto a clean branch from `origin/main`.

**Tech Stack:** Rust, Tokio, Bash 3.2, Python unittest, Git worktrees.

---

### Task 1: Close the archive writer-detection gap

**Files:**
- Modify: `src/archive/safety.rs`
- Test: `src/archive/safety.rs`
- Test: `tests/engine_generation_archive.rs`

**Step 1: Write the failing test**

Add a parser-level test containing a `trading_system` process whose current working directory is outside the repository. Require it to remain classified as an active writer.

**Step 2: Verify RED**

Run: `cargo test --release archive::safety -- --nocapture`

Expected: the external-worktree runtime is omitted.

**Step 3: Implement the minimal fix**

Make archive preflight conservatively reject any other `trading_system` or `trading-system` runtime. Continue excluding the archive command's own PID and fail closed when process inspection fails.

**Step 4: Verify GREEN**

Run the focused safety and archive integration tests.

### Task 2: Align shell grace budgets with Rust drains

**Files:**
- Modify: `scripts/start_services.sh`
- Modify: `scripts/start_clean_research.sh`
- Modify: `scripts/start_research_supervised.sh`
- Modify: `scripts/start_all_strategy_research.sh`
- Modify: `tests/start_services_script.rs`
- Modify: `tests/test_process_tree.py`

**Step 1: Write the failing test**

Require the service owner to allow at least the 30-second Rust shutdown contract and require each outer owner to give its direct child a larger deadline than the child gives its own descendants.

**Step 2: Verify RED**

Run: `cargo test --release --test start_services_script runtime_launchers_allow_rust_drain_budget -- --nocapture`

Expected: fail because every current owner defaults to two seconds.

**Step 3: Implement the minimal fix**

Use explicit nested defaults: service 35 seconds, clean owner 40 seconds, supervisor 45 seconds, and all-strategy owner 50 seconds. Pass the smaller child budget explicitly at each launch boundary so inherited environment variables cannot collapse the safety margin.

**Step 4: Verify GREEN**

Run Bash syntax, launcher tests, and process-tree tests.

### Task 3: Split the pending work into reviewable commits

**Files:**
- Include project source, tests, README, and the six relevant 2026-07-30 design/plan documents.
- Exclude: `output/`, `tmp/`, and `docs/plans/2026-08-03-video-generation-throughput-benchmark.md`.

**Step 1: Create native archive commit**

Commit the Rust archive subsystem, CLI surface, Python archiver retirement, dependencies, archive docs, and safety fix.

**Step 2: Create graceful shutdown commit**

Commit shared Rust shutdown handling, runtime drains, direct-child shell lifecycle, nested budgets, tests, and shutdown docs.

**Step 3: Create unified Alpha window commit**

Commit exact-window Alpha report provenance and the unified settled-window watcher wiring.

### Task 4: Integrate on latest main

**Files:**
- Create worktree: `/private/tmp/trading-system-runtime-infrastructure`
- Create branch: `codex/runtime-infrastructure-integration`

**Step 1: Create a clean worktree from `origin/main`**

Verify the main baseline before migrating the three commits.

**Step 2: Cherry-pick in dependency order**

Apply native archive, graceful shutdown, then unified Alpha window. Resolve overlapping Cargo, CLI, dispatch, tests, and README changes by preserving both current-main behavior and the new infrastructure.

**Step 3: Verify**

Run focused archive, shutdown, launcher, Alpha-window, and process tests; then run `cargo fmt --check`, `git diff --check`, `cargo test --release`, and `cargo build --release`.

**Step 4: Publish**

Push the integration branch and create a pull request targeting `main` without directly modifying `main`.
