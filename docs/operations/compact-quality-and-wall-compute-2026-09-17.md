# Compact quality separation and Wall computation repair

## Scope and behavior

This repair follows the isolated market stability test. It does not start production RAW/OOS, modify historical captures, change model logic, or relax realtime freshness/causality gates.

- Valid past exchange events delivered late are retained in the existing factual bucket. The extensible `data_quality_flags` field records `delayed_source_rows`; strict compact range coverage remains `Degraded`.
- Local observation/receive inconsistency, exchange-internal inconsistency, and excessive future exchange clocks remain rejected. Future clocks are checked against the earliest local observation/receive clock, so mixed clocks cannot silently acquire complete quality.
- Compact SLO now exposes independent increments for `missing_seconds`, `late_source_rows`, `rejected_source_rows`, and `publish_failures`. Archive quality is not a websocket disconnect. Additive `depth_compact_slo.v1` diagnostic fields retain compatibility with old `FeedObservation` readers; legacy `dropped_events` contains only late/rejected rows, not seconds or failed partitions.
- Vacuum peer statistics maintain a bounded sliding sorted neighborhood instead of repeatedly sorting overlapping neighborhoods. Exact peer contents, center exclusion, duplicate ordering and linear quantile interpolation are preserved. Candidate analysis still updates every depth frame; topology cadence is unchanged.
- Coverage-only depth context reads cached scalar coverage without producing a second full wall/lifecycle snapshot. Formal API snapshot generation, generation admission and freshness checks remain unchanged.

## Real captured-input replay

Read-only replay of `/private/tmp/market-stability-cz1vtI/logs/depth_delta_tape_v3.csv` through the repaired accumulator:

| Measure | Result |
| --- | ---: |
| Captured source rows | 446,367 |
| Retained compact input rows | 446,367 |
| Delayed source rows previously rejected | 2,308 |
| Quality-flagged second buckets | 1 |
| Rejected / out-of-order rows | 0 / 0 |
| Missing factual seconds | 23 |

No data was invented for those missing seconds. The replay does not rewrite the prior staging/archive files and does not prove exchange ground-truth completeness. A separate disk round-trip regression verifies that a delayed bucket remains degraded when queried.

## Equivalent-computation benchmark

Release, 10,000 nonuniform gaps, radius 25, 40 paired rounds with alternating order; each round verifies identical statistical checksums. After all our builds ended, median local peer-statistics elapsed time: original repeated sort **5.278ms**, sliding neighborhood **1.345ms**, about **3.93×** faster. Independent per-window tests also compare exact peer bits and all tested quantiles, covering edges, duplicates, signed zero and invalid peers.

These are local algorithm measurements, not full analysis/network latency or a promise that the prior 394ms live scheduling tail disappeared. Earlier runs overlapped heavy builds; the figures above are from the no-build repeat, not exclusive isolation of the whole computer. Sliding array updates are O(radius) per level, not O(log radius).

The same no-build repeat of the full worker test (6,000 levels/side, 50 frames, 12,800 trades, both persistence workers) measured full analysis P50 **4.928ms**, P95 **9.042ms**, maximum **12.443ms**, with no queue drops or computation failure. With only 50 frames, reported P99 coincides with the sample maximum; this is not a live tail guarantee.

The first concurrently compiled pressure run passed 6/7 scenarios but failed the sustained research writer test (`healthy stream overflowed or writer failed`); full analysis also reached 161ms. This failure is retained, not counted as a pass. Failure evidence remains at `/private/var/folders/p_/g3p10fjd4n5gnj16wlwp8bt40000gn/T/path-pressure-98912-1789640066683263000`. Exact queue-overflow versus write-error cause was not captured by that generic assertion, so resource contention is a hypothesis, not an established root cause. No queue or quality gates were relaxed to accommodate it.

After our compilers ended, the complete release pressure binary passed **7/7** scenarios in **63.58s**. The sustained writer handled **600,000 trades / 606,000 commands**, about **9,999.68 trades/s for 60.002s**, with **zero drops**, shutdown queue zero and **8.32ms** drain. Producer enqueue P99 was **4.208µs**; maximum wall call **8.143ms**, thread CPU **17.75µs**, estimated off-CPU **8.125ms**. This does not establish that the earlier contention failure is resolved or that every call is sub-millisecond.

Default workspace library tests passed (core 68, infra 170 at that run, research 115, runtime 774, root 2); the separately added SLO failure/retry regression also passed. Final infra library rerun passed **171**, with the optional capture replay ignored by default and then explicitly passed separately. A sandboxed attempt denied binding local mock-server ports in 10 tests; rerunning with local-test permission resolved those permission failures without code changes. Root integration checks passed: architecture 168, compact archive 13, Wall 16. Script isolation and timing-display checks passed 2 each. Workspace all-target check, formatting and diff whitespace checks passed. Release runtime build passed; SHA256 `30c42c09b1afff2a4eb2750e9bfe7e2d25dfa1fee560f202e99646c89ca90f99`.

No production processes were started or restarted. Running collectors still require an operator-controlled restart to use the new executable. No merge/push/deploy or archive migration occurred.

## Reproduction

```sh
TRADING_COMPACT_REPLAY_CSV=/private/tmp/market-stability-cz1vtI/logs/depth_delta_tape_v3.csv \
  cargo test -p trading-infra --lib compact_replay_retains -- --ignored --nocapture
cargo test -p trading-infra --lib compact_slo_ -- --nocapture
cargo test -p trading-runtime --lib liquidity_wall_v2 -- --nocapture
TRADING_OFFLINE_STRESS_BATCHES=6000 \
  cargo test --release -p trading-runtime --lib offline_stress -- --ignored --nocapture --test-threads=1
```

The capture path is an optional operator-provided fixture, not a dependency of default tests.
