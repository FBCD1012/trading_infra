# Four-model rolling historical backtest

**Goal:** Compare complete joint, joint+trade, joint+wall, joint+trade+wall on identical historical windows.

**Architecture:** Reuse Rust preserved-joint training unchanged. The pretrained joint remains frozen because its cutoff precedes the entire local dataset; enhancement layers are refit within each expanding historical prefix. No current enhancement parameters are applied to their own past.

**Tech Stack:** Rust, immutable JSON manifests, existing SHA256 checked Binance replay.

## Approved design and data contract

User approved chronological historical training/evaluation of all four structures.
Join local windows to official replay by unique ten-minute window identity.
Require equal strike, target, M2/M3 and phase180 Path; preserve local trade/wall
snapshots and use official last-at-or-before settlement. Record exclusions.
The public replay excludes flat/stale windows; disclose that selection limitation.
This is historical reconstruction on previously inspected data, not fresh OOS.

## Steps and tests

1. Write failing Rust tests for alignment, future settlement rejection, expanding
   prefixes and unique test coverage; run `cargo test -p trading-research --lib preserved_joint::rolling::tests`.
2. Add research wrapper and repeatable `--official-replay` CLI argument; reuse
   the existing 60/15/10/15 split, label purging, OOF experts and residual selection.
3. Prefixes start at 240, advance to ceil(previous/0.85), and include final prefix.
   Score each test window only on its first eligible fold; retain all fold manifests.
4. Save input/provenance hashes, models, splits, pooled predictions, metrics and
   paired hourly-block intervals under a new output directory.
5. Run focused tests, research tests, fmt/workspace check; build release, run
   backtest and independently recompute pooled metrics and split boundaries.

No changes to live collectors, gates, algorithms, existing datasets or frozen
artifacts. No git commit, push or promotion authorized. Dirty worktree preserved.
