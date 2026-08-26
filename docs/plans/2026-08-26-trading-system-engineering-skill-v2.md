# Trading System Engineering Skill V2 Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Update the personal trading-system engineering skill to prevent architectural regression and unsafe runtime/research changes in the current workspace.

**Architecture:** Keep the entrypoint concise and route conditional guidance into focused references. Encode stable engineering invariants, not transient model coefficients or one-off incidents.

**Tech Stack:** Markdown skill resources, YAML UI metadata, Codex skill validator, shell content audits.

---

### Task 1: Record the failing baseline

**Files:**
- Inspect: `/Users/dongqing/.codex/skills/trading-system-engineering/SKILL.md`
- Inspect: `/Users/dongqing/.codex/skills/trading-system-engineering/references/architecture.md`

1. Verify the current skill does not describe `trading-core`, `trading-infra`, `trading-runtime`, and `trading-research` ownership.
2. Verify it lacks Future OOS producer/freshness supervision and current model governance.

### Task 2: Update the skill entrypoint and architecture

**Files:**
- Modify: `/Users/dongqing/.codex/skills/trading-system-engineering/SKILL.md`
- Modify: `/Users/dongqing/.codex/skills/trading-system-engineering/references/architecture.md`
- Create: `/Users/dongqing/.codex/skills/trading-system-engineering/references/code-quality.md`

1. Replace obsolete single-crate ownership with the current Cargo workspace dependency direction.
2. Add stable code-quality, compatibility, and verification invariants.
3. Keep the entrypoint compact and route detail to references.

### Task 3: Update domain and lifecycle references

**Files:**
- Modify: existing Alpha, Liquidity, Paper/Backtest, and Display/Runtime references.
- Create: `references/research-models.md`.
- Create: `references/runtime-oos.md`.

1. Describe current model families and evidence gates without freezing coefficients.
2. Describe producer ownership, health/freshness checks, process locks, canonical data roots, and no-empty-polling behavior.
3. Preserve schema, artifact, and historical-data safety rules.

### Task 4: Validate

1. Run `quick_validate.py` against the skill directory.
2. Audit that every reference is linked from `SKILL.md`.
3. Audit required workspace, model, OOS, schema, and test vocabulary.
4. Confirm `agents/openai.yaml` still permits implicit invocation.
