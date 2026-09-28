# Vision + Local RAW Joint Evaluation Plan

**Goal:** Produce actual fixed-M2/M3 + frozen latest-Path fusion metrics using causal, explicitly reconstructed M0 inputs.

**Architecture:** Infra verifies official archive SHA256 and reads its sole CSV. Research reconstructs pre-T0 volatility with the existing Vision replay formula, merges only local RAW window identities/strikes, and saves anchors with a new replay schema. Fixed joint trainer consumes replay anchors without retraining direction/Path bases. Live services untouched.

**Tech Stack:** Rust, official daily USD-M BTCUSDT 1m zip/checksum, local frozen RAW dataset, existing logistic kernel.

1. Inspect local cache and existing replay/live volatility formulas. Confirm official availability (Sept14/15 available, Sept16 HTTP404 at check).
2. Write failing pure Rust test proving pre-T0 close-only volatility, full minute continuity, and future-price exclusion. Implement reader/reconstructor and observed offline builder.
3. Verify official SHA256, build immutable reconstructed anchor dataset, bind source archives and local input hashes. Do not label reconstructed values exact-live.
4. Run fixed joint training on eligible windows. Actual verified reconstruction yielded120 eligible windows, meeting the existing minimum without changing it or adding a small-sample bypass. Keep release gates false and disclose the23-window retrospective diagnostic holdout.
5. Verify hashes, time cutoffs, and saved prediction replay; generate Loss/AUC/Brier/ECE comparisons with sampling uncertainty and limitations. Complete focused, architecture, format and workspace checks.

No live promotion, restart, commit, merge or push.
