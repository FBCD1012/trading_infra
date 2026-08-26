# Trading Skill Token Optimization Design

## Goal

Reduce the context cost of `trading-system-engineering` without changing its engineering policy, authority boundaries, model governance, or operational safeguards.

## Baseline

- Entrypoint: 468 words / 3,743 bytes.
- Eight references: 2,578 words.
- Total instruction set: 3,046 words.
- The entrypoint is loaded whenever the skill applies; references are intended to load only for the relevant task.

## Chosen Design: Semantic-Preserving Editorial Compression

Keep the existing skill and eight-reference topology. Compress the entrypoint to 180–220 words, remove duplicated explanations from references, and retain one authoritative home for each rule. Do not split the project contract into several independently triggered skills and do not introduce an always-loaded common reference.

The entrypoint retains only:

1. the four-crate dependency boundary and thin root-package role;
2. global safety and evidence invariants;
3. a compact inspect/change/verify/report workflow;
4. exact routing from task type to reference.

References retain domain-specific judgment:

- architecture and code ownership;
- code-quality and refactoring standards;
- model, calibration, causality, and release governance;
- long-running producer/OOS lifecycle;
- Alpha, liquidity/order book, Settlement Kernel/backtest, and CLI/display rules.

Repeated global statements such as preserving schemas, not weakening gates, protecting untracked data, and separating display from behavior appear once in the entrypoint unless a domain reference adds a distinct operational consequence.

## Semantic Coverage Contract

Compression must preserve these observable rule families:

- workspace ownership and forbidden dependency edges;
- model/rule/state-engine/schema terminology;
- dynamic typed configuration and protocol compatibility;
- data provenance, causality, immutable artifacts, and Future OOS separation;
- Brier, Log Loss, AUC, ECE, Pinball, coverage, calibration, and release gates;
- producer ownership, locks, freshness, empty-poll prevention, restart, and shutdown;
- Settlement Kernel idempotency and recovery;
- order-book sequence integrity, cancellations, spoofing, and feature prevalence;
- CLI state layering and prediction-versus-settlement display;
- authorization boundaries for trading promotion, shutdown, cleanup, merge, and push.

## Validation

- The original entrypoint must first fail the 220-word target.
- After editing, every reference remains linked exactly once and no reference is orphaned.
- A semantic audit checks every rule family above across the entrypoint and references.
- `quick_validate.py` must pass and implicit invocation must remain enabled.
- No strategy code, model artifact, runtime state, or research data changes.
