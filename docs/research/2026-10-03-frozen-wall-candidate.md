# Frozen active-Wall candidate — batch 1

Artifact: canonical runtime root `artifacts/research/joint_active_wall_frozen_20261003_v1/model.json`.
Identity: `6d621f7ac2d4cc0dd13d6ace0340e397f575b46444464f90604df603883b892f`.
Frozen at 2026-10-03 04:54:37.533 UTC. Research only, not deployed.

Selected the latest chronological fold (UTC 2026-10-01 test day) of proximity-v2 rebuilt Wall, not the best-scoring test day. Training labels end Sep28 23:20 UTC; selection Sep29 22:20; calibration Sep30 23:50. Original frozen M2/M3+Path stays embedded and unchanged. No new fitting.

101 saved latest-fold expert forecasts reproduced bit-for-bit. This verifies packaging, not new OOS performance. The three-fold aggregate performance previously reported is not the score of this one frozen artifact.

Inference boundary accepts an original probability bound to the exact original file SHA and precomputed ordered features without labels. Missing/ineligible Wall or unavailable expert inputs returns the original full probability vector. Active valid Wall allows the complete expert vector, including any FLAT mass. New window must start after frozen_at and predict within the existing phase180+2s deadline.

Validation: 245 research library tests pass; workspace all-targets check and format pass. Includes invalid artifact checksum/tree, prefreeze admission, late prediction, wrong original identity, future expert inputs and fallback tests. Review identified partial directory publication; subsequent source repair stages both files and validation before atomic rename, with an injected-failure regression. The already verified immutable v1 package was preserved, not overwritten.

Remaining batch 2: causal online feature adapter, paired prediction ledger, settlement scoring, restart and Ctrl-C lifecycle, user CLI and launch command. No running process or collector was changed.
