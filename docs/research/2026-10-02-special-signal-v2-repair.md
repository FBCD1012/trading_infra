# Special signal V2: first-node repair

This is an offline development repair, not a live promotion or fresh Future OOS.

## Corrected contract

- Select the first checkpoint marked `QUALIFIED_JOINT` from checkpoint-time decisions, by observed time and stable ID, independently of settlement validity or input file order.
- If its settlement or causal input is invalid, exclude that episode instead of replacing the observation with a later checkpoint.
- Preserve the frozen V1 source, chronological boundaries and whole-episode forward-label purge. All-stage data determine the original split/purge; only first nodes enter training and scoring.
- Select depths 2/3 on validation against a train-only smoothed prior. A tie or worse validation loss selects `NO_SIGNAL_PRIOR`; test does not choose models.
- Artifact schemas are `special_signal_tree.v2` and `special_signal_comparison.v2`. Feature protocol remains V1 because feature definitions did not change.

## Reproduction

```sh
cargo run -p trading-research --bin train_special_signal_models -- \
  --input-dir artifacts/research/special_signal_models_v1_20261002_verified/sources \
  --output-dir artifacts/research/special_signal_models_v2_20261002_first_node_verified
```

Output directories are immutable: choose a fresh directory to repeat the command.

## Result

The verified output has 2,331 first-node events: train 1,383, validation 459, test 466, purged 23. These are episodes, not 2,331 statistically independent ten-minute market windows. Both temporal boundaries exactly match the frozen V1 report.

All three shallow-tree families (trade, wall, combined) failed to beat the prior on validation. They select the prior. Test recovery-success metrics: log loss 0.695895, AUC 0.5, Brier 0.251373, ECE 0.047707. These are **recovery-success**, not unconditional UP ranking metrics. Mapping recovery probability to UP is included in test predictions but not interchangeable with the report AUC.

This prevents choosing a worse model by default; it does not establish alpha or show that simply collecting more data will solve the problem. Old and new metrics cannot be interpreted as paired improvement because checkpoint populations differ.

## Verification and remaining work

Research library tests: 229 passed. Research all-target check, formatting and diff whitespace checks passed. Live collectors, Runtime gates, wall algorithms and existing artifacts were not changed.

The predeclared signal-by-signal model experiment and checksum-verified 92-day Binance Vision trade-only expansion remain separate follow-up work. No historical wall lifecycle is fabricated, no five-minute labels are relabeled ten-minute, and this local repair does not claim that historical expansion has run.
