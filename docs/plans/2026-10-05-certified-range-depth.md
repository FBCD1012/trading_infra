# Certified Range Depth Implementation Plan

> **For Claude:** Use superpowers:executing-plans to execute the approved tasks with review checkpoints. Implementation is in the existing dirty checkout to preserve the already-integrated research work; no commit or branch manipulation is authorized here.

**Goal:** Supply causal 20/100/200 bps bid/ask depth facts for research without treating a partial local book as a complete book.

**Architecture:** Core owns versioned midpoint-relative cumulative quantity/notional and snapshot coverage contracts. Infra retains immutable price boundaries from each REST snapshot while continuous deltas update the book. Runtime computes the facts on the existing ordered worker and publishes an optional field on the V2 API. Research projects only complete, fresh, same-source, already-received observations at T0/M2/M3 into the existing 12-value range feature contract.

**Tech Stack:** Rust, serde, existing snapshot/delta reconciliation and liquidity V2 publication.

## Scope and approval

User approved building missing depth inputs. Preserve the dirty checkout, old models and samples. No extra REST polling, no wall algorithm/gate changes, no live restart, no auto orders. Do not claim Binance archive/live parity from matching dimensions: archive reference-price definition and actual live coverage still require validation before model promotion.

## Tasks (test first, execute in this session)

1. Add core `range_depth.rs` and `tests/range_depth.rs`: midpoint boundaries, cumulative quantities/notional, inclusive edges, invalid/crossed book rejection, partial vs complete, overflow. Run `cargo test -p trading-core --test range_depth` red then green.
2. Extend infra `orderbook.rs` and add `tests/orderbook_coverage.rs`: snapshot boundary immutability, zero-size removals, far deltas not extending coverage, sequence gap invalidation, new snapshot resets identity. Run the focused test red then green.
3. Extend runtime `DepthAnalysisInput`, driver construction and Wall V2 publication with an optional `aggregate_depth`. Preserve near-book bands and candidate features. Add pipeline/reset/API backward compatibility tests, then run affected runtime/core/infra tests.
4. Add research `live_range_depth.rs` and focused tests: receipt/event clocks, run/config/symbol/snapshot lineage, invalid-latest barriers, incomplete bands, exact 12-feature numerical parity with historical projection. Missing inputs return explicit errors, never zeros.
5. Run focused regressions, workspace all-target check, review changed code and write a factual verification note. Do not switch frozen model or report it live until base-model compatibility and archive semantics are verified.

## Limits

The Binance USD-M `/fapi/v1/depth` documented maximum is 1000 price levels. A fixed count does not guarantee 200 bps coverage. Coverage remains anchored at snapshot outer prices, not the farthest later delta. No synthetic extrapolation or extra polling to disguise missing depth.

## Implemented interface

When the existing Wall V2 analysis pipeline is enabled, `/v2/liquidity/snapshot` now has an optional `aggregate_depth` field (`range_depth.v1`). It is independent of whether any wall candidate qualifies, and leaves `near_book` and frozen V3 features unchanged.

- `reference_price_kind = best_bid_ask_midpoint`; 20/100/200 bps means 0.2%/1%/2% from this midpoint, not 20/100/200 price levels.
- Each band reports bid/ask cumulative quantity, USDT notional, level count and separate `coverage_complete` flags.
- `snapshot_coverage` binds the original snapshot update ID and fixed bid floor / ask ceiling prices. Remote deltas and cancellation of an outer level cannot extend or erase that certificate; a new snapshot replaces it.
- `depth_update_id`, `exchange_event_at_ms`, `received_at_ms` bind the aggregate to an actually applied update. An ignored old delta cannot relabel the current book.
- No valid book/identity means no aggregate. A partial band remains an explicitly partial observed sum, not an eligible model input. Cached invalid generations remove the aggregate.
- Existing task diagnostics include `depth.range_aggregate`. No extra REST calls, terminal output, or unbounded queues were added.

The research `ReceivedRangeDepth::from_snapshot` / `project_range_depth` adapter exposes the historical experiment's 12 numerical transforms for exact receipt-selected T0/M2/M3 observations. It rejects missing/partial/stale/changed-source input and never reselects late observations into an earlier phase. This adapter is **not yet dispatched by the frozen live inference runner**; the old model remains unchanged.

## Review corrections reproduced before repair

Independent review found and rechecked four boundaries:

1. Current book + ignored old delta identity: bind ID and both clocks using `matches_applied_depth`.
2. Receipt-selected phases reselected by exchange time: regression produced `[599997, 720000, 720000]` instead of `[599997, 719997, 720000]`; share only the mathematical transform, not historical selection.
3. Invalidated cached generation retaining coverage: clear the optional aggregate in `invalidate_snapshot`.
4. HTTP-aged depth age counted twice: check absolute event freshness and the supplied duration without adding generation elapsed again.

Focused tests reproduced these failures and passed after correction. Static re-review found no remaining blocking issue. Actual live coverage and archive reference-price parity remain unverified; therefore no frozen model promotion or process restart was performed.

## Verification outcome — 2026-10-05

- `cargo check --workspace --all-targets -j 2`: passed after review fixes.
- 73 focused/regression tests passed: core range depth 4 + V2 contracts 6; infra coverage 4; runtime resync 6 + V2 replay 3 + cached freshness 3 + full ordered worker 1; research historical dynamic 8 + live depth 6 + dynamic wall 11 + V3 joint 21.
- Targeted rustfmt checks passed; touched tracked implementation diff whitespace checks passed.
- Existing frozen `artifacts/research/v3_joint_enhancement_20261004_v1/wall_candidate.json` SHA-256 remains `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`.
- Not performed: full-workspace test sweep, release binary rollout, live market run, real 200 bps coverage-rate measurement, archive/local reference-price parity proof, or frozen model replacement. Rebuild/restart the source in a separately verified rollout before expecting the new API field from an already-running process.

## Continuation: bounded read-only source acceptance

User requested continuation of the coverage/parity validation. Keep the current source and models untouched. Add a Rust audit of the latest 24 **closed, checksum-verified** depth segments, freezing the selected manifest list before reading. This is a snapshot-receipt audit, not a live-frame coverage-rate estimate or model evaluation.

1. Add failing pure tests for snapshot footprint: exact midpoint coverage, an asymmetric boundary, malformed snapshots, and the maximum jointly certifiable symmetric radius `(ask_ceiling-bid_floor)/(ask_ceiling+bid_floor)*10000`.
2. Implement `range_depth_audit.rs` in research and a thin `audit_range_depth` CLI. Reuse Infra's verified archive reader and snapshot certificate validation. Persist every audited snapshot/rejection, aggregate counts, immutable source manifests and binary SHA. Never read active tape, open writers, modify checkpoints, issue REST calls, or overwrite outputs.
3. Run focused tests, build the CLI, execute bounded local audit and independently reconcile the saved totals. Compare source definitions using Binance primary documentation. Do not equate general midpoint documentation with exact historical-file parity.
4. If certified intervals cannot support the historical model's inputs, record the blocker with measured evidence. Do not fill missing bands, silently replace the candidate, or widen its input contract.

### Acceptance evidence — 2026-10-05

Artifacts: `artifacts/research/range_depth_snapshot_audit_20261005_v1/{protocol.json,snapshots.jsonl,report.json}`. The source list was frozen to closed segment epochs 175–198. Audit binary SHA-256: `30cd6c9b9a84fd98bc291dce7c60395d138dad2838c59151ea20090a246e672c`.

- 24 closed segments, 880,667 verified records. Data receipt bounds: 2026-10-03 19:24:34.882 UTC through 2026-10-04 22:14:41.124 UTC. Zero local ingress-sequence gaps within this selected span; this does not prove absence of transport interruptions.
- 30 normalized REST recovery snapshots, all valid and each containing 1,000 bids + 1,000 asks. Snapshot receipt bounds: 2026-10-03 21:31:06.254291 UTC through 2026-10-04 19:34:21.661504 UTC.
- Complete bid/ask/both snapshot counts for each of 20, 100 and 200 bps: **0 / 30**. These are snapshot counts, not training samples or time-weighted live coverage.
- Bid snapshot extent: min 14.9775, lower-order p50 15.2726, max 16.6472 bps. Ask: min 14.3371, p50 14.9515, max 16.5165 bps.
- Even moving the midpoint anywhere inside the fixed certificate cannot fit a double-sided 20 bps band for any of these 30 certificates. The largest possible symmetric radius is 16.2997 bps. Additional isolated outer deltas do not establish completeness between that level and the snapshot boundary.
- This blocks promotion of the current 20/100/200 bps historical candidate from the presently certified input, not use of the existing near-price Wall evidence. No runtime/model replacement was made.

Primary-source cross-check: Binance's [liquidity-analysis FAQ](https://www.binance.com/en/support/faq/detail/afd1ccded7ca41108b281c927fefa3a0) defines aggregate depth relative to the midpoint, in base quantity or notional. [USD-M Order Book documentation](https://developers.binance.com/docs/derivatives/usds-margined-futures/market-data/rest-api/Order-Book) caps the REST response at 1,000 levels. Neither establishes numeric identity between this local reconstruction and daily bookDepth CSV rows. Exact archive parity remains unverified.

The initial audit completed before a non-calculation selection-scope repair: old, unselected manifests must not block a recent-N audit. A file-level regression reproduced the failure, then passed after selecting names first. The regression also verifies that selected corrupt data cannot generate COMPLETE and existing outputs cannot be overwritten. Static re-review found no remaining blocking issue. The audit result remains immutable. Its generic timestamp caveat must be read specifically as the **local normalized stored payload** omitting exchange timestamps, not the Binance REST response itself.

Fresh checks: research 19 tests (audit 5, causal live adapter 6, historical dynamic 8) passed; `cargo check --workspace --all-targets -j 2` passed; targeted rustfmt/diff whitespace passed. Independent Node reconciliation verified snapshot-row and protocol SHA-256, counts/denominators, both-side coverage, impossible-radius counts, and sum of verified segment records. Current frozen candidate SHA is still `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`.

No full workspace test sweep, continuous replayed-frame coverage estimate, archived/live numeric parity test, retraining or live rollout was performed in this continuation.

## User-selected route 2: complete live source investigation — 2026-10-05

Keep the trained `trade_range_depth.dynamic` candidate; do not substitute the trade-only family or retrain to conceal unavailable inputs. Rechecked `historical_dynamic_enhancement_20261005_v2/fold_06/trade_range_depth.json` SHA-256: `6c636a3829fa80fe7dede71b3d233213de8826c65514b31a6fd454e631ca8790`. The current V3 candidate SHA remains unchanged. This continuation inspected local evidence and public provider documentation; it did not start a feed, invoke a credentialed endpoint, change inference, or purchase access.

### Source acceptance status

| Source | Evidence | Decision for this frozen candidate |
| --- | --- | --- |
| Binance public USD-M depth | [REST documentation](https://developers.binance.com/docs/derivatives/usds-margined-futures/market-data/rest-api/Order-Book) has a 1,000-level maximum. The local closed-tape snapshot audit above found 0/30 complete for every required band. | Existing verified coverage is insufficient. More requests of the same snapshot do not inherently extend its range. |
| Tardis Binance futures feed | [Exchange-specific collection details](https://docs.tardis.dev/historical-data-details/binance-futures) explicitly describe REST-generated initial snapshots with the top 1,000 levels and subsequent depth updates. | Not evidence of a complete initial 200 bps book. “Full-depth updates” alone cannot certify previously unseen, unchanged levels. |
| Kaiko live L2 | [Stream documentation](https://docs.kaiko.com/stream/cefi-spot-market-data/bids-and-asks) describes snapshots plus updates and authenticated access. Its [data dictionary](https://docs.kaiko.com/explore-our-data/data-dictionary) lists derivatives coverage for this tier. | A candidate for verification, not an accepted source: Binance BTCUSDT perpetual entitlement, initial range completeness, batch completion, latency and archive parity remain unverified. Do not treat general product wording as a Binance-specific guarantee. |
| CoinGlass pair range depth | [Futures endpoint](https://docs.coinglass.com/reference/futures-orderbook-history) supports exchange/pair selection, lists 1m as its smallest aggregation interval and 5s cache refresh, and gives range examples starting at 0.25%. | No verified drop-in compatibility. The examples do not establish whether 0.2% is supported; interval aggregation is not necessarily an instantaneous snapshot. API access, midpoint definition, units and publication timing must be checked. Never relabel 0.25% as 0.2%. |

The old official Binance historical-download document is not a realtime solution: it describes T+1 delivery and restricted access, with historical service caveats. No claim about current entitlement or availability is inferred from that old document. Daily Vision files remain retrospective inputs, not data available at a live decision cutoff.

### Required evidence before an external adapter or rollout

1. A user-authorized source/endpoint and access arrangement. Do not request API secrets in chat or scan unrelated credential stores. No subscription, account creation or vendor outreach is authorized.
2. Exact market: Binance USD-M BTCUSDT perpetual, not spot, inverse futures, cross-exchange aggregation, or liquidation estimates.
3. Cumulative bid/ask quantity and USDT notional at exactly 20/100/200 bps from the same BBO midpoint, with a verifiable completeness boundary. Missing bands cannot be zero-filled or extrapolated.
4. Snapshot/update continuity and publication semantics, including exchange, provider and local receipt times. Retain raw input; reject late, partial or inconsistent observations at T0/M2/M3.
5. Numerical comparison against historical `bookDepth` on overlapping archived observations, plus prospective receipt-time validation. Equal dimensions alone are not parity.
6. A full frozen inference bundle using the historical candidate's matching M2/M3/path/joint base identities. Do not graft its expert onto the old launcher base. Keep independent OOS output identity and RESEARCH ONLY / NO TRADE.

**Current outcome:** source investigation complete for the checked options, but no available, authenticated, same-definition complete live source has been validated. Live integration is not complete. The next external dependency is the user's available provider/interface access (or a decision to obtain one); all model parameters, samples, checkpoints and running services were preserved.
