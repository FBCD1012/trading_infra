# Fixed M2/M3 + Latest Path Joint Implementation Plan

**Goal:** Implement the approved path-conditional interaction algorithm without retraining direction bases.

**Architecture:** Pure fusion remains in trading-core; research loads frozen M2/M3 and latest RAW Path artifacts, replays only verified causal inputs, splits eligible windows chronologically, fits fusion and independent calibration. Thin offline CLI initializes observability; no live promotion/restart.

**Tech Stack:** Rust, serde, existing logistic kernel, frozen quantile heads, SHA256, ComputeObserver.

1. Add failing tests for frozen direction replay, strict M0 anchor/strike/clock requirements, latest Path selection cutoff, and blocked training with no aligned inputs.
2. Implement `fixed_joint_model.rs`, preserving the previous RAW experimental trainer separately. Copy exact base files into immutable runs, bind their hashes, do not call any base fitting functions.
3. Use latest Path frozen heads (not replacement Path or direction training); exclude windows at/before Path model selection cutoff. Group phases by window. Fit path-interaction fusion on earliest eligible windows, select L2 next, fit calibration next, diagnose last with boundary embargo.
4. Compare no-path, additive-path, interactive-path predictions on identical windows, calibrated and raw. Mark failed calibration experimental, never auto-select on diagnostic labels.
5. Add observed `train_fixed_joint_model` CLI with explicit artifact/anchor inputs. Produce a BLOCKED report before training when no valid inputs; do not invent volatility anchors.
6. Verify focused red/green tests, research/core regressions, architecture, fmt and workspace check. Test real inputs; if blocked, report exact missing input counts and keep all old artifacts/data untouched.

**Known input risk:** New RAW files do not carry M0 anchors; previously found M2/M3 ledgers do not overlap. Frozen Path was selected through the old validation cutoff, so only later windows are eligible for honest new fusion fitting.

No commits, merge, push, live promotion or collector changes in this task.
