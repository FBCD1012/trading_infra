# Preserved Joint Enhancement Implementation Plan

**Goal:** Enhance the deployed frozen interactive Path/M2/M3 model as a whole, not rebuild its components.

**Architecture:** Replay its exact existing feature transform and learned fusion coefficients at phase 180. Fit causal trade/wall experts on the same settlement label, then a bounded probability-residual tree conditioned on the full joint probability and expert evidence. Identity correction is always eligible. No changes to live inference or collectors.

**Tech Stack:** Rust, existing frozen inference and research dataset, immutable JSON artifacts.

1. Verify the launcher artifact hash matches the dataset frozen artifact. Reconstruct the complete interactive probability, require fusion cutoff before each window and prohibit phase-120 use. Test identity and coefficient sensitivity.
2. Add tests for zero correction, signed bounded correction, simplex preservation, past-only folds and reject wrong artifact identity. Run failing tests before implementation.
3. Reuse the immutable 373-window aligned dataset and its chronological split. Trade/wall experts use expanding-time cross-fits; correction fits on their out-of-fold outputs, with regularization toward zero. Keep trade-only, wall-only and both variants.
4. Select depth/strength on validation including identity; on the separate calibration block only shrink the correction, retaining identity if no improvement. Freeze settings before reading diagnostic test outcomes. Do not calibrate toward prevalence.
5. Compare to the complete frozen joint on identical windows; save per-window probabilities, source hashes and full frozen baseline. Previously inspected test windows are explicitly development diagnostics, not new OOS. No promotion claims.
6. Run focused, research and architecture tests plus workspace check; train the real candidate, independently reload/recompute predictions, report actual changes. Do not commit, merge, push or restart live processes.
