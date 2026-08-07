# README Reorganization Design

**Date:** 2026-08-07  
**Scope:** Documentation only  
**Audience:** Operators first, developers second

## Objective

Reorganize the project README so a new operator can start the complete research system, understand each data and strategy pipeline, locate outputs, and diagnose readiness problems without reading source code. Preserve enough architectural detail for developers to find module boundaries and verification commands.

This change does not alter market-data collection, strategy logic, probability models, settlement behavior, persistence, or runtime configuration.

## Problem

The existing README contains valuable research context, but operational instructions, architecture notes, historical designs, and current commands are interleaved. Recent upgrades to liquidity health, independent Volume Profile windows, Open Interest sharing, Crowd Entry Monte Carlo output, concurrent settlement, Settlement maintenance, and reporting are difficult to discover as one coherent system.

## Chosen Structure

Use one layered README as the primary entry point:

1. Project positioning and safety boundary.
2. System data-flow overview.
3. Quick-start commands for the complete research runtime and individual pipelines.
4. Current pipeline catalog with inputs, outputs, readiness, and trading impact.
5. Data-readiness and health semantics.
6. Output-directory catalog.
7. Architecture and module boundaries.
8. Settlement and concurrency semantics.
9. Configuration, maintenance, and troubleshooting.
10. Testing and development workflow.

Long research explanations will be summarized and linked to focused documents under `docs/research` and `docs/plans` instead of dominating the primary operational guide.

## Content Rules

- Commands must match existing CLI subcommands and script options.
- The complete startup path must be visually prominent.
- Research, Paper, and Live boundaries must be explicit.
- Fixed payout semantics (`+0.8R/-1R`) must not be presented as exchange-guaranteed economics.
- Readiness must distinguish feed freshness from feature-window coverage.
- Volume Profile 10m, 1h, 4h, and 24h windows must be described as independent.
- OI and liquidation degradation must be described as observable health states, not silently substituted data.
- Crowd Entry output must label Monte Carlo settlement probability, calibration state, trigger time, and fixed settlement boundary clearly.
- Multiple logical contracts may await settlement concurrently, while SQLite and append-only file persistence remain transactionally serialized.
- Settlement online maintenance and explicit offline compaction must be presented as separate operations.
- Output paths must be grouped by owning pipeline.
- Historical or optional modules must be labeled so they are not mistaken for mandatory startup dependencies.

## Verification

Before completion:

- Check all cited scripts and CLI commands against the repository.
- Check local Markdown links and referenced paths.
- Run Markdown whitespace validation with `git diff --check`.
- Run the repository's formatting and test gates even though this is a documentation-only change.

## Non-Goals

- No strategy threshold changes.
- No model-chain redesign.
- No runtime process-manager changes.
- No database migration or compaction execution.
- No removal of research records from the repository.
