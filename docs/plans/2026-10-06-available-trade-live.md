# Available Trade Live OOS Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Run the latest chronological fold_06 trade-enhanced model beside its matching frozen M2/M3+Path on new real market windows, and persist paired prospective predictions and settlements.

**Architecture:** Reuse JointOos, phase snapshots, durable ledgers, paired scoring, compact panel, Trace and the ownership-aware fixed-joint launcher. Add a versioned immutable trade bundle and a model dispatch adapter; keep the old full-range bundle intact. Build canonical 99-field context from the recorded M2/M3 phases; the existing fitted expert selects its 63 compatible inputs. No aggregate-depth requirement or retraining.

**Tech Stack:** Rust Research/Core/Infra, existing ObservableModel, SHA256, atomic JSON/CSV, macOS Bash 3.2 launcher.

## Approved design and boundaries

- User chose A after superseding B: latest chronological fold, not best historical test score. No seven-fold live ensemble, coefficient changes, trading, merge/push or data cleanup.
- Preserve current dirty `codex/wall-evidence-continuity`; required new protocols/artifacts are uncommitted here and would be absent in a clean worktree. No Git mutations.
- Freeze exact fold_06 bases/joint/model bytes from `available_trade_walkforward_20261006_v1`; hash-pin the source report, dependencies, feature contract and selection clock.
- Target remains T0+600s using observations through T0+180s, not entry+600s. Start only after freeze, preheat and a full prospective T0. Missing trade context falls back exactly to original with a reason; no backfill after deadline. Local continuous depth has no trained eligible model and is not represented as active.
- Display original/expert/final UP probability and learned weight; direction and settlement comparison; paired sample counts and LogLoss/AUC/Brier. Metrics include settled valid paired events only. Compact TTY does not scroll; Trace and ledgers preserve full evidence.
- Start research collection using the existing shared REST gateway and owner-aware launcher, with a new output directory. Preserve unrelated services. Respect REST cooldown. Do not claim Future OOS scores before actual settlement.

## Task 1 — Freeze and inference contract (TDD)

Create `src/available_trade_live.rs`, `tests/available_trade_live.rs` and freeze CLI. First failing tests: new bundle loads exact model; wrong bytes/cutoff rejected; 401 saved holdout inputs reproduce existing outputs; same phase context uses canonical order; missing flow returns exact original; invalid phase clocks fail. Extend ObservableModel with a tested detailed prediction result (expert, final, weight), preserving existing arithmetic. Add FrozenJoint schema dispatch. Run focused tests and explicit local artifact tests.

## Task 2 — Existing recorder/CLI integration (TDD)

Add frozen enhancement dispatch to `dynamic_joint_live`, reuse LiveDynamic persistence/scoring, and do not start the depth poller for the trade-only branch. Add synthetic end-to-end tests for freeze, pending-not-scored, settlement, restart replay, duplicate idempotency and deadline rejection. Extend panel's trade route to show recorded expert/weight and paired metrics; preserve other routes. Add `scripts/start_available_trade_joint_oos_live.sh` forwarding only to the existing fixed-joint lifecycle with separate artifact/output defaults. Test shell syntax and existing launcher lifecycle regressions.

## Task 3 — Verify and run

Run scoped rustfmt, focused Rust tests, Research library tests, launcher tests, workspace all-target check, build release binaries with `-j2`, and independent code review. Record pre-existing broader failures separately. Freeze immutable candidate, validate it, check gateway/producer identity and readiness, then start the new research launcher. Observe readiness, prediction inputs/probabilities/weight and, when available, genuine settlement metrics. Persist a verification/live status report with exact hashes and explicit counts. No claim that a short session establishes model quality.
