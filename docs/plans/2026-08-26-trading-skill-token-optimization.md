# Trading Skill Token Optimization Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Reduce the automatically loaded trading-system skill context while preserving every engineering and research constraint.

**Architecture:** Keep one discoverable skill with a compact router entrypoint and eight task-specific references. Remove repeated prose, not policy; verify both size and semantic coverage after each edit.

**Tech Stack:** Markdown, YAML, Python validation, shell word/byte measurement.

---

### Task 1: Lock The Baseline

**Files:**
- Inspect: `/Users/dongqing/.codex/skills/trading-system-engineering/SKILL.md`
- Inspect: `/Users/dongqing/.codex/skills/trading-system-engineering/references/*.md`

1. Measure word and byte counts for the entrypoint and references.
2. Run a 220-word entrypoint assertion and verify it fails because the current entrypoint has 468 words.
3. Record semantic coverage for architecture, configuration, research metrics, OOS lifecycle, settlement, liquidity, display, and authorization.

### Task 2: Compress The Entrypoint

**Files:**
- Modify: `/Users/dongqing/.codex/skills/trading-system-engineering/SKILL.md`

1. Retain concise frontmatter triggers.
2. Replace the verbose workspace and invariant sections with compact ownership and safety rules.
3. Keep a short inspect/change/verify/report workflow.
4. Preserve explicit task-to-reference routing.
5. Verify the entrypoint is at most 220 words and every reference remains linked.

### Task 3: Deduplicate Domain References

**Files:**
- Modify: `/Users/dongqing/.codex/skills/trading-system-engineering/references/*.md`

1. Remove only statements already guaranteed by the entrypoint or another authoritative reference.
2. Convert verbose prose into compact rules without weakening MUST/NEVER semantics.
3. Keep unique model, runtime, settlement, liquidity, Alpha, architecture, and display decisions.
4. Re-run word counts and semantic coverage after the refactor.

### Task 4: Validate The Skill

**Files:**
- Verify: `/Users/dongqing/.codex/skills/trading-system-engineering/agents/openai.yaml`

1. Run `quick_validate.py` against the skill directory; expect `Skill is valid!`.
2. Check missing and orphaned reference links; expect none.
3. Check every semantic rule family from the design; expect all present.
4. Confirm `allow_implicit_invocation: true` and `$trading-system-engineering` remain in UI metadata.
5. Confirm the project worktree contains no new changes except these plan documents and pre-existing research artifacts.
