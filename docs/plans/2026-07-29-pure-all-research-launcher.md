# Pure All-Research Launcher Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Add one public command that starts every research pipeline without performing any archive or reset operation.

**Architecture:** A thin Bash entry parses `--config` and `--bind`, exports them, and `exec`s the existing all-strategy supervisor. The prior combined archive-and-start entry is removed; the Python archiver remains a separate maintenance implementation.

**Tech Stack:** Bash 3.2, Rust integration tests, existing research supervisor.

---

### Task 1: Specify the pure launcher

**Files:**
- Modify: `tests/start_services_script.rs`

**Step 1: Write a failing test**

Require `scripts/start_all_research.sh` to:

- parse as Bash;
- accept `--config` and `--bind`;
- contain no archive command, archive option, deletion, truncation, or move;
- forward `CONFIG_PATH` and `BIND_ADDR`;
- `exec bash scripts/start_all_strategy_research.sh`.

Also require `scripts/start_fresh_all_research.sh` not to exist.

**Step 2: Verify red**

Run:

```bash
cargo test --quiet --test start_services_script pure_all_research
```

Expected: fail because the pure launcher does not exist and the combined entry still exists.

### Task 2: Implement the startup-only entry

**Files:**
- Create: `scripts/start_all_research.sh`
- Delete: `scripts/start_fresh_all_research.sh`

**Step 1: Implement minimal argument handling**

Support `--config PATH`, `--bind ADDRESS`, and help. Reject unknown or missing
arguments before starting any service.

**Step 2: Hand off runtime ownership**

End with:

```bash
CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
  exec bash scripts/start_all_strategy_research.sh
```

Do not reference the archive implementation anywhere in this script.

**Step 3: Verify green**

Run the focused Rust launcher test and `bash -n scripts/start_all_research.sh`.

### Task 3: Make documentation operator-focused

**Files:**
- Modify: `README.md`

Replace the combined archive/start instructions with the single public startup
command. State explicitly that startup never archives or resets data. Keep
archive implementation details out of the startup instructions.

### Task 4: Complete verification

Run:

```bash
cargo fmt --all -- --check
cargo test --quiet --test start_services_script
cargo test --quiet
git diff --check
```

Expected: all commands exit zero.

Commit only the launcher, its tests, and documentation. Do not stage `output/`
or `tmp/`.
