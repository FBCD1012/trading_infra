# Range Source Identity Repair

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Compare producer identity with producer identity while preserving wall-engine continuity and honest partial-depth rejection.

**Architecture:** V1 and V2 HTTP responses share producer identity headers. Infra returns V2 body and receipt provenance separately; the old body-only client API remains compatible. Research retains both producer run and wall-engine run, checks the former against trade inputs and the latter across phases. No wall algorithm, feature formula or trained coefficient changes.

**Tech Stack:** Rust, axum response headers, reqwest, existing bounded poller and frozen OOS ledgers.

## Scope and approval

The user approved the preceding proposal to unify producer identity checks while retaining wall-engine continuity. Alternatives rejected: deleting the comparison (permits cross-source mixing), or overwriting the wall run ID (breaks lifecycle provenance). Continue in the existing dirty feature checkout because the V3 integration is uncommitted here; preserve unrelated changes, samples and old runs. No Git operations or live process restart. The user asks to explain 200 bps incompleteness, not substitute or retrain the model.

## Tasks

1. Add a failing runtime HTTP test: V2 must return the actual process run header while its JSON wall run remains unchanged. Add failing research tests using unequal producer/wall IDs: same producer passes, missing/foreign producer fails, wall/config changes fail. Keep existing partial-depth and receipt-time regressions.
2. Add the same existing V1 producer headers to V2. Extend Infra with a sourced-response wrapper and preserve `fetch_snapshot`. Carry that wrapper through the bounded poller; do not create a second network request.
3. Add optional producer identity to `ReceivedRangeDepth` (old records deserialize as unknown, never inferred from wall ID). Require it at the dynamic trade/depth join. Preserve all wall-run/config/snapshot checks and partial depth rejection. Test no-header compatibility for legacy readers and fail-closed dynamic admission.
4. Since the collector build identity changes, use a new default `logs/v3_full_dynamic_future_oos_v2` ledger, never rewrite the active v1 ledger. Same frozen model artifact. Do not restart a live producer to roll out silently; report both producer and collector need updated binaries.
5. Run focused runtime/Infra/research tests, launcher regression, workspace all-target check and release builds. Reconcile immutable model SHA and saved live coverage evidence. Review before handoff.

## Observed source boundary

At 2026-10-05 20:10:33 Asia/Shanghai, local midpoint was 86059.05. The snapshot certificate bounds were 85887.90–86154.80, equivalent to bid 19.8875 bps / ask 11.1261 bps. A 200 bps band required 84337.869–87780.231. The local observed sums contained 6253 bids / 6606 asks inside that band, but those additional changed prices do not certify unseen unchanged levels. Runtime already requests `DEPTH_LIMIT = 1000`.

Binance USD-M public `/fapi/v1/depth` documents a maximum of 1000 levels: https://developers.binance.com/en/docs/catalog/core-trading-derivatives-trading-usd-s-m-futures/api/rest-api/market-data#order-book . No added REST polling, invented 2000 limit, wider certificate, or zero fill is permitted. Complete live 200 bps input remains a separate source capability blocker, not a successful repair claim.

## Repair evidence

- Before repair, two research regression tests failed: a correct producer with a distinct wall-engine ID was rejected, while absent producer metadata could be accepted when the wall name happened to equal the trade source. The actual V2 router test failed because its producer header was missing.
- After repair: producer/receipt/fallback tests 9/9; five-line display tests 6/6; synthetic full collector freeze/settlement/restart test 1/1; range adapter tests 7/7; V2 router identity test 1/1; wall replay/coverage tests 3/3; Infra sourced/legacy HTTP client tests 2/2. New CLI text distinguishes missing producer identity from a genuine mismatch.
- A read-only independent review followed the complete header → client → bounded poller → receipt → dynamic join path and found no new high/medium issue. Wall run/config/certificate and temporal checks remain in force. This is not acceptance of complete live 200 bps input.
- Frozen model SHA-256 remains `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`. The collector build identity changes from `116f20877b1f14916f1e838fd391c55fbd32354799ca32693ec9ceb2e15b46ef` to `88734a5a3f8074f772a531c3468d435cf1149dffe710140c167d801f083e21eb`.

## Rollout boundary

Both `trading_system` (V2 HTTP producer) and `fixed_joint_probability_oos` (consumer) require the rebuilt binary on their next launch. An already-running producer does not gain headers when the file on disk changes. Old sources remain explicitly ineligible for the range expert; they are never assigned fabricated producer identity.

The default V3 launcher now uses `logs/v3_full_dynamic_future_oos_v2`; the original `v1` ledger remains untouched. Operators must gracefully stop the prior owned workflow before starting the new one. A separately owned shared producer must be coordinated separately, not killed or replaced by this repair. No live restart, ledger migration, sample cleanup or model retraining was performed.

Final verification passed: workspace all-target check; research library 340/340 (including ignored artifact-backed regressions); launcher lifecycle regressions 29/29; both release builds; frozen-bundle `--validate-only`; actual local PTY redraw/Ctrl-C regression; targeted rustfmt and `git diff --check`. No actual market test or process restart was performed. Full-workspace tests are not part of this narrow repair; previously reported unrelated architecture-gate failures are not claimed fixed.

Release binary SHA-256:

- `trading_system`: `e274b30859328cefcb2ca3f1cfe912c3a945d2ce48660e36b3ddcb3ca5c39f5f`
- `fixed_joint_probability_oos`: `1a03d28d0cb457ae665d63f616469fa4fe28aac85234ed05065c17167e2632c6`
