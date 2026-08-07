# README Reorganization Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the mixed historical README with a current operator-first guide that accurately documents startup, pipeline ownership, readiness, outputs, settlement, maintenance, and developer verification.

**Architecture:** Keep one layered `README.md` as the navigation and operations entry point. Derive every command, path, and lifecycle statement from the current scripts, CLI definitions, configuration, and focused design documents; link out to research and implementation records for deeper history.

**Tech Stack:** Markdown, Bash launchers, Rust/Clap CLI, YAML configuration, SQLite Settlement store

---

### Task 1: Inventory the Current Runtime Surface

**Files:**
- Read: `scripts/start_all_research.sh`
- Read: `scripts/start_all_strategy_research.sh`
- Read: `scripts/start_services.sh`
- Read: `scripts/start_clean_research.sh`
- Read: `scripts/start_polymarket_probability.sh`
- Read: `src/main/cli.rs`
- Read: `src/main/dispatch.rs`
- Read: `config.yaml`

**Step 1: Record authoritative startup commands**

Confirm the complete research launcher, core liquidity/Alpha launcher, Crowd Entry command, and Polymarket collector command directly from their parsers.

**Step 2: Record current output paths**

Extract configured paths for Settlement, Alpha, ten-minute pricing, Poly/Fusion, microstructure, daily/risk reports, and Crowd Entry.

**Step 3: Record operational semantics**

Cross-check readiness, independent Volume Profile coverage, OI/liquidation health, concurrent logical settlement, single-writer persistence, online retention, and offline compaction against current code and focused design documents.

### Task 2: Rewrite the Operator-Facing README

**Files:**
- Modify: `README.md`

**Step 1: Replace the introduction and status section**

State the research purpose, BTCUSDT scope, Research/Paper/Live boundaries, and fixed `+0.8R/-1R` experiment semantics.

**Step 2: Add the data-flow overview**

Document `Binance/Polymarket -> Liquidity Service -> Features -> Alpha/Research -> Settlement -> Reports`, including the distinction between shared infrastructure and optional sidecars.

**Step 3: Add verified quick starts**

Include commands for the full research session, the core services, Crowd Entry, Polymarket probability collection, health inspection, and graceful stop behavior.

**Step 4: Add the pipeline catalog**

For each active pipeline, list its input, output, readiness rule, and whether it can affect trading decisions.

**Step 5: Add readiness and output catalogs**

Explain feed freshness versus feature coverage, list independent Volume Profile windows, describe OI/liquidation degradation, and group generated files by pipeline.

**Step 6: Add architecture, settlement, and maintenance sections**

Explain module ownership, logical settlement concurrency, serialized durable writes, non-blocking runtime maintenance, and the explicit offline compact command.

**Step 7: Add troubleshooting and development sections**

Cover startup build time, port conflicts, incomplete order books, OI oscillation, Polymarket connection failures, Settlement tracing, format checks, tests, and release build verification.

**Step 8: Link historical research**

Replace long embedded research essays with concise summaries and links under `docs/research` and `docs/plans`.

### Task 3: Verify Documentation Accuracy

**Files:**
- Verify: `README.md`
- Verify: cited scripts and local Markdown targets

**Step 1: Validate shell syntax for cited launchers**

Run:

```bash
bash -n scripts/start_all_research.sh scripts/start_all_strategy_research.sh scripts/start_services.sh scripts/start_clean_research.sh scripts/start_polymarket_probability.sh
```

Expected: exit status 0 with no output.

**Step 2: Validate Markdown whitespace**

Run:

```bash
git diff --check
```

Expected: exit status 0 with no output.

**Step 3: Validate Rust formatting**

Run:

```bash
cargo fmt --check
```

Expected: exit status 0.

**Step 4: Run the repository test gate**

Run:

```bash
cargo test --all --no-fail-fast
```

Expected: all tests pass.

**Step 5: Confirm only documentation changed in this phase**

Run:

```bash
git status --short
git diff --stat HEAD
```

Expected: only `README.md` is modified after the plan commit.

### Task 4: Commit the README

**Files:**
- Modify: `README.md`

**Step 1: Stage the verified README**

```bash
git add README.md
```

**Step 2: Commit**

```bash
git commit -m "docs: reorganize system README"
```

Expected: one documentation-only commit containing the README rewrite.
