# Process Evidence Collection Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Collect causal same-wall process evidence alongside continuous-radius samples and display truthful sample-loading/pairing status, without altering frozen inference.

**Architecture:** Reuse the existing sourced WallPoller and lifecycle projection. Research owns an additive `wall_process_collection.v1` sidecar: bounded, explicitly sampled observations, immutable window evidence, and separately sealed pair records referencing the existing context/depth/settlement hashes. Existing collectors, sample identities and models stay unchanged. The CLI projects the sidecar's verified counts; it never admits data.

**Tech Stack:** Rust, serde, existing atomic storage/seals, existing lifecycle projector and terminal renderers.

## Approved scope and working state

User approved option A and a CLI sample-loading state. Preserve the current dirty feature checkout (`codex/wall-evidence-continuity`): required continuous collector and model protocols are untracked here. A clean worktree lacks those dependencies; do not copy/commit unrelated user work. No live restart, promotion, sample rewrite, cleanup, merge or push. No new public depth source or fixed-radius prerequisite. Targets remain T0+10m, not entry+10m.

## Task 1 — Causal process evidence

Files: new `crates/trading-research/src/wall_process_collection.rs`, module export and focused tests.

1. Write failing tests against the new projector/collector: positive execution/refill across multiple observations; true zero distinct from absence and pending attribution; source/clock/gap/identity reset exclusions; no future snapshots; bounded evidence; mid-price response and sampled refill intervals.
2. Run focused test and record the missing-feature failure.
3. Keep sampled receipts for T0 through M3, including source run, wall engine run/config, generation/receipt clocks, quality evidence and counter observations. Reuse `project_episode` for stable same-wall intervals; migration/pending/visibility/reset splits remain explicit. Never call sampled intervals exact refill cycles or claim exact refill latency.
4. Save immutable, sealed evidence in an independent child directory. Bound memory and record overflow as unusable, never quietly truncate into a valid feature vector.

## Task 2 — Pairing and live collector integration

Files: continuous collector and `bin/fixed_joint_probability_oos.rs`.

1. Test idempotent reopen, corrupted seals, missing legacy evidence, invalid labels, source mismatch, and byte-identical old records.
2. Pass the existing wall poll batch to the sidecar before depth projection. No second socket/poller, runtime algorithm or REST request.
3. Pair evidence only with the same window/source and valid existing continuous context and non-flat settlement. Store hashes and canonical context/depth alongside process features in separate pair records. Keep pending, rejected and missing labels distinct.
4. Reopen verifies sidecar records and rebuilds counters; old windows without process evidence remain explicitly absent. Report load status and failure reasons.

## Task 3 — CLI and verification

Files: `collection_progress.rs`, collection panel, existing CLI tests; new report under `artifacts/verification/process_evidence_20261008/`.

1. Write failing renderer tests for absent/loaded/stale/stopped/corrupt reports, counts, no zero-for-unknown and no heartbeat spam.
2. Add a fixed process-sample row to the multi-chain panel and an equivalent compact collector status. Preserve existing bars and in-place terminal behavior.
3. Run focused tests, collector/progress/terminal/launcher regressions, scoped formatting, workspace all-target check and workspace tests. Report pre-existing failures honestly.
4. Use a bounded development build (`CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0`, jobs 2) after recent storage cleanup. Build affected release binaries only after tests; never replace running processes.
5. Produce a report distinguishing tested diagnostics/collection from actual new live sample coverage and unperformed retraining. Include source/protocol boundaries and operator command.

## Acceptance

- No model probability change or inference use of new process features.
- Every usable pair points to immutable, as-of, same-source evidence; missing never becomes zero.
- Read-only existing history remains unchanged; interrupted new evidence cannot become a completed usable window.
- CLI clearly separates evidence loaded, paired usable, waiting, excluded and legacy-without-process samples.
- Tests demonstrate actual execution/refill/price-response extraction; real zero-value cause is not declared proven by synthetic fixtures.

## Implementation outcome — 2026-10-08

All three scoped tasks implemented. Sidecar projection/persistence/pairing runs on a bounded background worker; immutable progress becomes visible only after commit. Independent review fixes cover stale queued label watermarks, one-budget shutdown, and avoiding repeated pairing commands while replaying history.

58 focused Rust tests, 40 launcher tests and 3 release PTY tests passed. Workspace all-target check and formatting passed. Full workspace test command stopped at two unrelated existing architecture checks (missing observability in historical_dynamic_enhancement and direct console count 382 > 376); no claim of a green workspace. Both affected release CLIs built. Current live collectors untouched. Details and evidence: artifacts/verification/process_evidence_20261008/REPORT.txt.
