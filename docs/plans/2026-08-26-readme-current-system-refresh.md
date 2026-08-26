# Current-System README Refresh Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Replace the root README with an accurate, operator-friendly description of the current layered trading system, dual CLI ownership, supported launchers, data boundaries, and verification workflow.

**Architecture:** Treat Cargo manifests, command ownership, launcher usage text, configuration, and current operations documents as primary evidence. Rewrite only `README.md`; preserve all runtime behavior and link detailed historical or model-specific material instead of duplicating it.

**Tech Stack:** Markdown, Rust Cargo Workspace, Bash launchers, local link and command-surface checks.

---

### Task 1: Freeze the README fact inventory

**Files:**
- Read: `Cargo.toml`
- Read: `crates/trading-core/Cargo.toml`
- Read: `crates/trading-infra/Cargo.toml`
- Read: `crates/trading-runtime/Cargo.toml`
- Read: `crates/trading-research/Cargo.toml`
- Read: `src/main/ownership.rs`
- Read: `scripts/start_all_research.sh`
- Read: `scripts/start_services.sh`
- Read: `scripts/start_ten_minute_pricing_display.sh`
- Read: `scripts/start_ten_minute_m4_future_oos.sh`
- Read: `scripts/start_path_risk_v2_live_oos.sh`
- Read: `scripts/start_polymarket_probability.sh`
- Read: `docs/operations/settlement-kernel.md`
- Read: `docs/refactor/2026-08-17-baseline-and-progress.md`

**Step 1: Record the physical crate and binary owners**

Confirm the manifests encode Core, Infra, Runtime, Research and the root package; confirm `trading_research` requires `research-cli` and `trading_system` remains the default Runtime binary.

**Step 2: Record the supported command owners**

Use `src/main/ownership.rs` to separate Runtime, Operations and Research commands. Treat compatibility forwarding as transitional, not the preferred Research interface.

**Step 3: Record launcher arguments from source**

Run:

```bash
for launcher in \
  scripts/start_all_research.sh \
  scripts/start_services.sh \
  scripts/start_ten_minute_pricing_display.sh \
  scripts/start_ten_minute_m4_future_oos.sh \
  scripts/start_path_risk_v2_live_oos.sh \
  scripts/start_polymarket_probability.sh
do
  bash "$launcher" --help
done
```

Expected: every launcher exits successfully and prints the options documented in README.

**Step 4: Identify stale README claims**

Run:

```bash
rg -n 'src/(exchange|liquidity|features|alpha|research|app|settlement)|legacy|shadow|cargo build --release$|target/release/trading_system (ten-minute|poly-two-leg|cross-market|risk-report|daily-report|ops-report)' README.md
```

Expected: the old physical module map and Research commands routed through the Runtime binary are listed for replacement.

### Task 2: Rewrite the root README

**Files:**
- Modify: `README.md`
- Reference: `docs/plans/2026-08-26-readme-current-system-refresh-design.md`

**Step 1: Replace the opening and safety contract**

State the system purpose, default `dry_run`, Research/Paper/Live meanings, Research-only non-promotion rule, and Settlement Kernel's non-execution responsibility.

**Step 2: Replace the architecture overview**

Document the allowed dependency flow:

```text
trading-core
    ▲
trading-infra
    ▲             ▲
trading-runtime   trading-research
    ▲             ▲
trading_system    trading_research
```

Explain each crate and both binaries. Name the compatibility forwarder as transitional.

**Step 3: Rewrite build and quick-start instructions**

Document separate builds:

```bash
cargo build --release --bin trading_system
cargo build --release --bin trading_research --features research-cli
```

Add verified examples for the complete research session, Runtime services, M2/M3 display, M4 Future OOS, Path Risk V2 Live OOS, Crowd Entry and Polymarket. Do not invent optional paths; use placeholders where a frozen artifact must be selected by the operator.

**Step 4: Rewrite pipeline and data ownership tables**

Keep only current supported pipelines. For each one state input owner, output/lifecycle owner, readiness or release gate, and whether it can affect execution.

**Step 5: Preserve accurate operational guidance**

Retain current Liquidity readiness, fixed-boundary settlement, SQLite maintenance, health checks, shutdown drain and data-preservation guidance. Remove executable Legacy/Shadow mode wording while retaining references to historical readers where relevant.

**Step 6: Replace development and document indexes**

Document both verification profiles:

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
cargo test --workspace --all-targets --all-features
```

Link the current architecture, Settlement operations, refactor status, M2/M3/M4 and Path Risk design material without copying historical implementation prose into README.

**Step 7: Review the diff for scope**

Run:

```bash
git diff -- README.md
git status --short
```

Expected: only `README.md` is modified by the implementation; existing untracked research assets remain untouched.

### Task 3: Validate README facts and links

**Files:**
- Test: `README.md`
- Test: `Cargo.toml`
- Test: `scripts/*.sh`
- Test: `docs/**/*.md`

**Step 1: Check referenced repository paths**

Extract local Markdown links from README and confirm each target exists. Expected: no missing local target.

**Step 2: Check launcher syntax and help**

Run:

```bash
bash -n scripts/start_all_research.sh
bash -n scripts/start_services.sh
bash -n scripts/start_ten_minute_pricing_display.sh
bash -n scripts/start_ten_minute_m4_future_oos.sh
bash -n scripts/start_path_risk_v2_live_oos.sh
bash -n scripts/start_polymarket_probability.sh
```

Expected: all commands exit zero.

Run each launcher's `--help` again and compare the documented flags. Expected: no README-only flag.

**Step 3: Check architecture terminology**

Run:

```bash
rg -n 'trading-core|trading-infra|trading-runtime|trading-research|trading_system|trading_research|research-cli' README.md Cargo.toml crates/*/Cargo.toml
```

Expected: README names match manifests and the Research binary build includes `--features research-cli`.

**Step 4: Run repository verification**

Run:

```bash
cargo fmt --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
cargo test --workspace --all-targets --all-features
```

Expected: all commands pass. Existing warnings may be reported but no new warning should originate from README-only changes.

### Task 4: Commit and prepare integration

**Files:**
- Modify: `README.md`

**Step 1: Inspect final status**

Run:

```bash
git status --short --branch
git diff --check
```

Expected: README is the only new implementation change; untracked data remains untracked.

**Step 2: Commit the README**

```bash
git add README.md
git commit -m "docs: refresh README for layered system"
```

**Step 3: Report without automatic integration**

Report the commit, validation evidence, and preserved local data. Do not merge or push unless the user explicitly authorizes those actions.
