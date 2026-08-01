# Crowd Entry Zone Lifecycle Fix

## Problem

The current forecast identity contains direction. A direction reversal inside the same wall-clock ten-minute window therefore creates a second forecast and settlement for the same zone. Degraded liquidity snapshots also print one pause line per event, flooding the terminal.

## Decision

Use one registration lifecycle per `window + normalized zone`. The first eligible direction is frozen as the research prediction. Later observations, including an opposite direction, update the registered record's score and price path only. They must not append another forecast row or register another settlement task.

This is preferred over overwriting the prediction with the latest direction because changing the prediction after registration would move the research hypothesis before settlement. Retaining both directional registrations is the current behavior and is rejected because it double-counts one zone event.

## State Flow

1. The first eligible observation for a zone registers one forecast and freezes its direction, entry, signal time, and target.
2. Later observations for the same zone update latest direction, scores, price extrema, and score history on the same record.
3. An opposite direction is represented as a path reversal/conflict, not a second registration.
4. Different normalized zones in the same window remain independent and may each register once.
5. Restart deduplication remains enforced by the recorder's persisted zone identities before settlement registration.

## Operational Logging

Track execution-grade state locally in the Crowd Entry runtime. Print `paused` only on the transition from ready to degraded, print `resumed` once on recovery, and print nothing for repeated snapshots in the same state.

## Data Compatibility

Keep the existing CSV columns and frozen forecast IDs for already-written rows. Add persisted zone-level deduplication in the recorder so legacy directional IDs cannot produce another registration for the same `zone_id` after restart. Existing duplicate rows are preserved as historical evidence and are not deleted automatically.

## Verification

- A long registration followed by an eligible short observation in the same zone produces one registration and one frozen direction.
- Two distinct zones in one window still produce two registrations.
- Recorder restart recognizes a previously delivered `zone_id` even when its old forecast ID contains a direction.
- Repeated degraded snapshots print one pause transition; recovery prints one resume transition.
- Process isolation and first Ctrl-C behavior remain unchanged.
