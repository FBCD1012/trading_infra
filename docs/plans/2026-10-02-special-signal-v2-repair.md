# Special signal V2 repair

Goal: fix first-observation sampling and validation fallback without changing live collection.

Architecture: keep the frozen V1 source and chronological boundaries. Select first qualified joint checkpoint using only checkpoint-time quality, before inspecting settlements; invalid first labels never backfill a later checkpoint. Purge complete episodes before selecting one node. Compare shallow tree candidates against the train-only prior on validation, allowing no signal. Preserve all old artifacts.

1. Add failing tests for causal node selection and prior fallback.
2. Implement selection and fallback in Research only; version artifacts V2.
3. Run focused and Research regression tests; rerun the frozen snapshot into a new directory.
4. Report validation/test metrics honestly as reused development holdout, not Future OOS.
5. Separately expand trade-only research with checksum-verified Binance Vision history. Do not manufacture walls or reuse five-minute labels for ten-minute predictions; this expansion is not part of the local repair's completion claim.
