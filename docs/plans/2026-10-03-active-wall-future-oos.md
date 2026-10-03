# Active Wall Future OOS Implementation Plan

> Use superpowers:executing-plans task-by-task, with review checkpoints.

**Goal:** Freeze the approved original-joint fallback / active-wall expert candidate for prospective research OOS.

**Architecture:** Original M2/M3/Path artifact stays unchanged. Package the latest chronological fold's Wall expert (not the best-scoring day) and causal metadata. Research inference returns paired original/final probabilities and an explicit routing reason. Runtime collectors remain untouched.

**Tech Stack:** Rust, serde, SHA256, existing research probability trees and OOS ledgers.

## Batch 1: immutable artifact and inference boundary

Files: `joint_microstructure_rebuild/frozen_wall.rs`, module registration and research CLI.

1. Write failing tests for clocks, protocol identity, missing wall fallback and tamper rejection.
2. Implement immutable model package with embedded original and Wall expert, hashes, feature order, source cutoff, freeze timestamp, fixed T0+600 target, phase180 and research-only flags.
3. Implement label-free inference boundary accepting already frozen original probability and feature vector, bound to exact original artifact identity. No wall or expert input unavailable -> exact original with reason. Never require settlement labels.
4. Build package from latest fold day20727 of the audited proximity-v2 experiment; no retraining or testing-based parameter changes. Verify reproduction against that fold's saved predictions. Run research tests, workspace check, format and code review.

## Batch 2: prospective paired recorder

Files: existing fixed joint OOS entry and a separate candidate recorder/CLI.

1. Capture phase120/180 Wall features causally, sharing the exact trained projection; do not read future observations or create placeholder labels.
2. Persist original/final probabilities, wall route and model identity before settlement, then score both on identical outcomes. Preserve existing deadlines, restart dedup and ownership.
3. Test absent wall, stale wall, missing phase120, late inference, crash/restart, matching settlement and one Ctrl-C. CLI shows one final probability plus explicit baseline/Wall route; background keeps full comparison.
4. Deliver a validated launch command. No automatic process shutdown, promotion or collector changes.

## Boundaries

First batch is not a running Future OOS. Historical 223-window results cannot be claimed as performance of a single final artifact. Final package uses the latest fold selected by chronology; frozen_at marks earliest admission of new windows. No weights or gate thresholds adapt during OOS.
