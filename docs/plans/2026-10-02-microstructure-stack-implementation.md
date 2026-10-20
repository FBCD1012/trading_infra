# Implementation: phase-aligned M2/M3 stack

User approved the redesign. Use existing fixed ten-minute window semantics unless corrected.

1. Add a read-only verified closed Raw Tape visitor in Infra. It must never open the active journal, create a checkpoint or start a writer. Test malformed frames and monotone sequence checks.
2. Research builder freezes the current 120/180-second observation prefix, replays archived aggTrades and rebuilds the original direction/Path inputs plus T0 strike and T0+600 label. Preserve all gaps, schema checks, receive/availability clocks and source hashes. Reject unavailable windows with counts. Keep flat outcomes.
3. Train separate 120/180-second heads. Fit trade and wall multiclass tree ensembles, generate expanding-time out-of-fold expert predictions for stack fitting, and compare base, trade, wall and combined variants. Keep old direction/Path artifacts frozen and enforce their cutoffs.
4. Report chronological validation/test probability and payout metrics; handle flat as loss and one entry per contract. Keep candidate artifacts, split memberships and source manifests immutable. No live promotion.
5. Run meaningful causal/flat/stacking tests, execute the real data build and train when enough matched windows exist, then verify serialized predictions and report actual coverage and results. Missing data must never be synthesized as walls or zero flow.
