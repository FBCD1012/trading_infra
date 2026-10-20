# Range-depth replay comparison and frozen inference integration

User-approved continuation: reuse existing reconstruction, closed archives and replay; add range-depth comparison and model integration. Work in the existing dirty feature checkout, retaining all prior work. No collector restart, model retraining, gate relaxation, deletion, merge or push.

## First implementation batch

1. Extend `DepthCandidateReplay` with an optional ordered range-observation schedule and range evidence. Reuse the same snapshot/delta/generation/gap state. Preserve existing candidate replay behavior. Tests first: inclusive cutoff, late prerequisite, retroactive archive-gap invalidation, far deltas remain uncertified, stale/event clock, closed-segment endpoint.
2. Add a bounded, read-only Rust comparison command. Read checksum-verified local Binance bookDepth ZIPs and selected closed depth segments; produce immutable protocol, per-point comparisons and a report. Report observed sums separately from certified complete ranges; retain missing/rejected rows. Compare receipt-as-of at the archive timestamp, not a claim of exact exchange-time equality or live availability. Never select a favorable clock shift. Record source and binary hashes, coverage, temporal skew and quantity/notional/imbalance differences.
3. Expose label-free frozen-family dynamic inference and a receipt-causal depth adapter. Do not refit or use the fixed-50/calibrated branch. Prove parity with existing offline predictions and exact base fallback on invalid depth. This is the feature/inference seam, not a live promotion: the selected expert still requires its matching upstream M2/M3/Path/joint base bundle and qualified depth.

## Verification and delivery

- Run focused new tests red then green and existing replay/live-range/historical model regressions.
- Run a bounded local continuous replay against overlapping archive dates, without network requests or active Tape reads; independently reconcile report counts.
- Run workspace all-target check and targeted formatting. Review changed boundaries, fix reproduced issues, retain test logs and report paths.
- Report explicitly whether range parity/completeness passed. If not, stop promotion while retaining the diagnostic and integration work. No partial range may enter a frozen expert as full depth.

## Implemented batch (not live promotion)

- `DepthCandidateReplay::for_range_cuts` / `range_at`: reuse the original snapshot/delta bridge and invalidation state, capture ordered arbitrary receipt cutoffs, and revoke already-captured range evidence when a later local sequence reveals an archive gap. Far deltas enlarge observed extent only. Default candidate replay stays unchanged.
- `compare_range_depth`: bounded 1–7 UTC-day read-only comparison using existing verified Tape and ZIP readers. Immutable outputs retain quantities, notionals, coverage certificates, lineage, gaps, clock skew, signed errors and per-day denominators. No network downloads, active Tape access or checkpoint writes.
- `FittedFamily::predict_dynamic` and `predict_received_range`: label-free feature/inference seam for the selected dynamic branch, using the same 103 context/trade inputs plus 12 range values and the existing trained gate. Incomplete input preserves the exact base probability and rejection reason; no fixed-50 or implicit calibration. Matching upstream base identity remains the future runner's responsibility; this is deliberately not wired into the current live launcher.

Independent review identified an empty narrow-range case that aborted the whole comparison. A regression first failed with `COMPARISON_EMPTY_BAND`; the repair retains zero observed quantities and records undefined imbalance as null. Static re-review found no remaining blocking issue in this batch.

Fresh targeted regression: 42 passed (22 replay, 4 comparison, 9 historical dynamic, 7 live range). A separate explicit ignored-artifact test passed on all 401 fold_06 test windows: label-free inference probability and dynamic weight match the saved historical predictions bit-for-bit. No fitting occurs in that artifact test. Frozen candidate hashes remained unchanged:

- Selected `trade_range_depth.json`: `6c636a3829fa80fe7dede71b3d233213de8826c65514b31a6fd454e631ca8790`.
- Existing V3 `wall_candidate.json`: `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`.

## Continuous replay evidence — 2026-10-05

Artifact: `artifacts/research/range_depth_replay_comparison_20261005_v1/` (protocol, sources, per-point comparisons, report, independent acceptance reconciliation). Trace: sibling directory ending `_trace`. Period: **2026-09-28 through 2026-09-30 UTC**. Command:

```bash
TRADING_OBSERVABILITY_DIR=artifacts/research/range_depth_replay_comparison_20261005_v1_trace \
TRADING_OBSERVABILITY_TERMINAL=0 RUST_LOG=info \
target/release/compare_range_depth \
  --depth-closed artifacts/market_tape_v1/depth/BTCUSDT/closed \
  --reference-dir artifacts/research/historical_dynamic_enhancement_20261005_v2/depth_supplement \
  --output artifacts/research/range_depth_replay_comparison_20261005_v1 \
  --start 2026-09-28 --end 2026-10-01 --max-segments 96
```

Existing output is immutable; reruns require a new output directory. Selected 51 closed segments, 1,877,562 verified frames, 1,624,939 applied deltas and 322 restored snapshots. Three checksum-verified reference ZIPs supplied 8,640 timestamps; 5,348 matched (61.90%) and 3,292 remained explicitly unavailable.

Matched local/reference notional **absolute** relative differences (not signed bias and not a missing-depth fraction):

| Band | Bid median | Ask median | Bid P95 | Ask P95 |
| --- | ---: | ---: | ---: | ---: |
| 20 bps | 3.26% | 2.83% | 15.79% | 14.20% |
| 100 bps | 2.09% | 1.77% | 21.26% | 18.12% |
| 200 bps | 1.44% | 1.45% | 26.18% | 22.84% |

This is positive evidence that continuous reconstruction obtains substantial wide-range liquidity, despite the initial 1,000-level snapshot footprint. It is **not** correct to generalize the earlier snapshot-only 0/30 audit into “the infrastructure cannot observe 200 bps.” Conversely, numerical agreement does not prove all previously unseen unchanged levels are known. All double-sided completeness certificates remain false in this dataset. Timestamp precision and receipt alignment also contribute to measured differences.

Unavailable reference points: generation ended 1,554; generation started 287; exchange sequence gap 683; stale/future event 735; snapshot not bridged 33. These count affected reference timestamps, not disconnect events or lost packets.

Exploratory stratification by elapsed time since the first matched observation of each generation/snapshot found larger 200bps errors early. The two-side maximum absolute error median was 54.32% for the first 0–2 minutes (120 points), vs 1.90% after at least 10 minutes (4,890 points). This clock is only a lower bound on reconstruction age; it does not prove the root cause or justify a fixed 10-minute readiness gate. Investigate actual reset/restore clocks and reconstruction convergence before changing admission.

Independent reconciliation verified all output hashes, unique cutoffs, row/daily/rejection totals, source record totals, receipt bounds and per-point notional error arithmetic. Release build and `cargo check --workspace --all-targets -j 2` passed; golden fold parity reran successfully. Full workspace tests and prospective live rollout were not performed.

**Status:** first batch complete: continuous diagnostic + guarded inference seam. Full live runner integration remains unfinished. No model artifact, current collector, OOS ledger or launcher was replaced. Next work is actual restore-age/error attribution and a correctly pinned upstream M2/M3/Path/joint bundle, not rebuilding collection or inventing full depth from partial observations.

## Follow-up repair — user requested “修一下”

Scope: diagnose range-depth reset/error spikes with the same archived inputs, fix demonstrated reconstruction bugs, do not relax completeness/causality gates or promote/retrain a model.

Investigation found a replay/runtime difference: runtime buffers deltas while a REST snapshot is in flight; the historical replayer applies deltas to an existing book, then discards that bridge when the delayed snapshot arrives. A new regression failed with `SNAPSHOT_NOT_BRIDGED` despite having received a complete contiguous bridge before the snapshot response. Natural prevalence must be measured before attributing historical failures to it.

1. Record exact snapshot receipt/prerequisite and first bridge clocks, plus bounded snapshot/gap diagnostics with exchange IDs. Run the unchanged algorithm on the original 51 partitions into a new immutable diagnostic artifact.
2. Retain a bounded, same-continuity delta bridge for delayed snapshots; preserve raw data and reject insufficient history rather than guessing. Tests cover receipt cutoffs, snapshot authority, boundaries and bounded history.
3. Repeat the same replay, compare matched/unmatched counts and shared-point values, independently review, and explicitly distinguish this repair from remaining unknown out-of-snapshot depth and live model integration.

### Repair evidence and outcome

Implemented only in Research replay/comparison, not the live socket, runtime order-book, model artifacts or launchers. `DepthCandidateReplay` keeps a same-continuity suffix of successfully applied deltas (at most 1,024 frames / 64 MiB retained allocation). A REST response starts a new book from the snapshot, then reapplies the retained bridge through unchanged `OrderBook::apply_update` checks. All invalidations clear the suffix. Insufficient retained history still rejects; old untouched distant levels are never copied from the previous book.

Added exact snapshot receipt/prerequisite and first bridge clocks to range evidence, with backward-readable optional fields. Snapshot/gap diagnostics retain exchange IDs and are bounded at 8,192 records with explicit truncation counts. These describe archived receipt evidence, not historical post-fsync consumer availability.

Two regressions failed with `SNAPSHOT_NOT_BRIDGED` before the repair and pass afterwards. Additional tests verify generation/gap isolation, bounded-history rejection, snapshot authority, and receipt cutoff causality.

Natural same-identity evidence (generation 52): snapshot ingress **2,582,818** carried update ID **11,673,692,060,598**, while the already-applied book was **11,673,692,063,093**. Next ingress **2,582,819** correctly had `pu = 11,673,692,063,093`, but the old replay had reset to the older snapshot without its bridge and rejected it. There were **76** such delayed-snapshot failures in the baseline.

Immutable runs:

- Before: `artifacts/research/range_depth_recovery_before_20261005_v1/`
- After: `artifacts/research/range_depth_recovery_after_20261005_v1/`
- Independent reconciliation: the after directory's `acceptance.json`.

Both runs used identical source manifest identities/checksums and reference ZIPs: **51 partitions, 1,877,562 records, 8,640 reference timestamps**, September 28–30 UTC.

| Diagnostic | Before | After |
| --- | ---: | ---: |
| Matching receipt-as-of timestamps | 5,348 (61.90%) | 5,920 (68.52%) |
| Unmatched timestamps | 3,292 | 2,720 |
| Exchange bridge failures (events) | 94 | 18 |
| Failures tied to the original 76 delayed snapshots | 76 | 0 |
| Reference timestamps rejected for exchange gap | 683 | 0 |

**572 newly matched timestamps; none lost. All 5,348 shared timestamps have identical `local.depth` values.** Gap rejections do not all become accepted points: stale/future rejections increase from 735 to 847 once previously hidden stale observations become visible. All 18 remaining initial-bridge failures remain explicit; they were not bypassed. Generation markers and external-gap counts are unchanged.

`deltas_applied` counts applications, now including **313** snapshot bridge reapplications; it is not a unique-frame count. `bridge_history_evicted` counts normal bounded-cache turnover, not loss of archived raw frames.

This repair does **not** resolve wide-range completeness or numerical tail error. After-run 200 bps absolute notional errors: bid median **1.41%**, P95 **25.98%**; ask median **1.46%**, P95 **22.98%**. Common-point values are unchanged; aggregate changes reflect the added population. All three range completeness certificates remain unqualified. No live promotion or gate relaxation follows from this result.

Fresh verification: **68 focused/regression tests passed**, plus the separate frozen **401-window** golden parity test; release comparison build, workspace all-target check, targeted rustfmt and diff whitespace checks passed. Independent static review found no actionable P1/P2 issue in this scoped repair. Independent arithmetic/hash verification checked artifact hashes, identical source/reference identities, record/daily/rejection counts, unique cutoffs, receipt/bridge bounds, per-point notional differences and shared-point equality. Full workspace test suite and prospective live rollout were not performed.

**Follow-up status:** demonstrated delayed-snapshot replay bug fixed and verified against natural archived frames. Full range-source qualification and matching upstream frozen-bundle/live integration remain unfinished. Existing collector, samples and selected model parameters are untouched.
