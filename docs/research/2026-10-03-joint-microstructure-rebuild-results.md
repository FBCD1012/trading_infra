# Fixed-target joint microstructure rebuild: first development run

## Contract and implementation

Original frozen artifact SHA: `5ae59c796555cb8118b74a7617f21a84ce95887fc8dd518ee0053d0d4333ffa1`.
Keep frozen M2/M3 and Path outputs; rebuild the final conditional probability function with probability-space Brier gradient-boosted shallow trees. No logit-linear fusion, no original-probability correction cap. The exact original joint probability is a paired comparator, not an input anchor.

Decision at original T0+180; target original T0+600 relative to T0 strike. This is NOT entry+600. Inputs: base17, trade54, Wall60. Empty active-wall states are explicit, missing/stale snapshots are excluded. Calibration uses a separate block and selects prior-shrinkage strength; all four variants selected weight1 (no shrinkage).

## Provenance and eligibility

Dataset: `artifacts/research/joint_microstructure_hybrid_20261003_v2/dataset.json` under canonical runtime root.
SHA: `6d23ccfcbeb772a36bcbb36fb6015e7976dc666ebb424ae8b53113877db2e37c`.
Model output: `artifacts/research/joint_microstructure_rebuild_models_20261003_v1`.

608 paired windows. Split:363 train,92 tuning,59 calibration,92 test,2 purged. Labels and base inputs come from previously verified public historical replay; trade/Wall snapshots are locally recorded. Frozen outputs are recomputed and checked, phase prices cross-checked. Unknown/as-of rejection records invalidate snapshots; known later recorder failures are retained as provenance and do not select the population. The earlier575-window intake conservatively excluded future failures and is superseded, not overwritten.

The replay excludes ties and applies boundary freshness checks. This population is not an unconditional all-market sample. Local receive-time availability of public base features is not established. V6 event checkpoints are a different grain and are not padded into window counts.

## Results on identical92 development-tail windows

Test UTC:2026-10-01 02:40 through23:40 settlement.50 UP,42 DOWN,0 FLAT.

| Model | Log Loss | UP AUC | UP Brier |
|---|---:|---:|---:|
| Original frozen joint |0.647025|0.694762|0.227741|
| Rebuilt joint |0.636119|0.686429|0.223387|
| Rebuilt + trade |0.666852|0.639524|0.235459|
| Rebuilt + Wall |0.629184|0.697143|0.220265|
| Rebuilt + trade + Wall |0.660117|0.658810|0.232913|

Wall candidate repairs10 original direction errors but introduces9; none of the single original high-confidence error is repaired. The improvement is primarily probability quality in this slice, not evidence of broadly corrected direction mistakes. Trade additions did not improve these results. Do not pick new hyperparameters based on this tail.

This is an inspected historical development tail, NOT fresh Future OOS.92 windows on one date are insufficient to establish stable improvement or market-regime robustness. No significance claim is made. Next evaluation needs additional dates/rolling-origin validation and prospective frozen predictions; public trade archives cannot fabricate missing historical local Wall snapshots.

## Verification and deployment status

231 research library tests passed; research all-targets check passed. Independent Node audit recomputed loss/AUC/Brier/ECE from saved predictions, verified hashes, exact original comparator, split membership and purged boundaries. Audit script:`scripts/audit_joint_microstructure_rebuild.mjs`.

No workspace-wide test claim for this batch. No live deployment, collector changes, merge or push. Models remain research-only with actionable=false.
