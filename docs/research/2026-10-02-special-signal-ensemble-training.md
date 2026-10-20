# Special signal ensemble training

Three Rust models were fitted and saved in `artifacts/research/special_signal_ensembles_v3_20261002/`: trade (25 features), wall (30), and combined (55). Each model averages 16 event-bootstrap classification trees. Validation log loss selected depth from 2/3/4; minimum leaf weight was 69. Trained candidates are preserved even when validation rejects them; the gate no longer substitutes a prior for the candidate's reported predictions.

## Data and target

Input is the frozen local V6 source used by the first-node repair. It contains 2,331 first-node events: 1,383 train, 459 validation, 466 test, 23 purged. Train and validation forward outcomes end before the following split. Selection is based on the first joint-qualified checkpoint independently of settlement validity; rejected first labels do not backfill later observations. The original whole-episode purge remains in place.

The fitted positive class is recovery-direction success at observation +10 minutes. Inference also maps this to terminal UP probability. The two AUCs measure different rankings and must not be interchanged. Log loss and Brier remain equal under the per-row direction transformation.

## Actual fitted candidate results

| Model | Depth | Train loss | Validation loss | Test loss | Test recovery AUC | Test UP AUC | Test Brier |
|---|---:|---:|---:|---:|---:|---:|---:|
| Trade | 4 | 0.668363 | 0.690383 | 0.699164 | 0.501220 | 0.505937 | 0.252967 |
| Wall | 2 | 0.669125 | 0.702389 | 0.694198 | 0.532758 | 0.520612 | 0.250544 |
| Combined | 2 | 0.668742 | 0.701924 | 0.695050 | 0.538277 | 0.527810 | 0.250924 |

Train-only recovery prior: validation loss 0.694465; test loss 0.695895 and Brier 0.251373. Trade alone beats this prior on validation but not test. Wall and combined fail validation. The exploratory hourly-block paired loss intervals cross zero. None establishes a stable predictive advantage. The test period has already been examined during development, so this is reused development holdout, not fresh Future OOS. No live model is replaced.

## Reproduction and audit

```sh
cargo run -p trading-research --bin train_special_signal_models -- \
  --ensemble \
  --input-dir artifacts/research/special_signal_models_v1_20261002_verified/sources \
  --output-dir artifacts/research/special_signal_ensembles_v3_20261002
```

Use a fresh output directory when repeating; existing artifacts are immutable. Model files include source identity, trainer SHA, feature names, learned trees, training cutoff and validation gate. `split_manifest.json` records exact memberships; `test_predictions.json` stores all three candidates' 466 test predictions each.

Independent `verify.mjs` verified source checksums, disjoint split memberships, label boundaries, 16 saved trees per model, every prediction, and recomputed losses/Brier. Maximum prediction reproduction error was zero. Research library regression: 229 tests passed. Formatting and whitespace checks passed.

The Binance Vision 92-day expansion is not included in these models.
