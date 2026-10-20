# V3 wall candidate prospective OOS

Approved scope: user requests the third trained candidate in live OOS, reusing the existing original-joint paired pipeline. No retraining, trade execution, collector gate changes, old-ledger deletion, or merge/push.

Candidate: `artifacts/research/v3_joint_enhancement_20261004_v1/wall_candidate.json`, SHA-256 `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`. Base remains `5ae59c796555cb8118b74a7617f21a84ce95887fc8dd518ee0053d0d4333ffa1`.

1. Add failing tests for live/history projection equality, receipt cutoff, policy/source identity, exact original fallback and frozen artifact validation. Share feature arithmetic, not provenance: live HTTP receipts must not invent historical tape identities.
2. Add strict V3 loader and dispatch alongside legacy FrozenWall. Validate checksum manifest, base identity, protocol, feature ordering, temporal cutoffs, research-only status. Reuse LiveWall paired ledgers/settlement/Trace; capture pre-cutoff V3 evidence independently of legacy lifecycle qualification. Preserve frozen phases, reject source restart/gap within the window.
3. Reuse compact CLI/paired metrics/Ctrl-C/cooldown behavior; clearly label V3-used versus audit-only evidence. Add explicit V3 launcher with an independent output directory. Keep old launcher/ledgers unchanged.
4. Run targeted tests, launcher lifecycle tests, workspace checks/tests and independent code review; build release collector sequentially. Verify artifact identities remain unchanged.
5. Inspect existing process ownership/readiness. Start the new research OOS using a compatible source without stopping unrelated collectors. Confirm candidate identity and prospective output directory; do not claim a live prediction before one exists. If safe process replacement needs clarification, report it and provide the tested command.

Acceptance: no wall/missing/stale/incompatible input gives bit-exact original probability; valid V3 phases use identical 156-feature projection and frozen 0.5 enhancement weight; windows start after freeze; prediction deadline T0+182s; settlement T0+600s (not entry+10m); new ledgers only; no terminal loop spam or auto-trading.

## Verification, 2026-10-04

- TDD: missing live projection/loader, legacy-loader rejection of V3, missing wrapper, and misleading V3 audit statuses each failed before implementation and passed afterward.
- Research library: 319 passed; V3 integration: 21 passed; fixed-joint CLI test: 1 passed. Eight synthetic live scenarios cover valid input, absent input, depth gap, source restart, recovered poll failure, post-cutoff receipt, incompatible peer policy and empty candidates, including persisted recovery and paired settlement.
- Launcher lifecycle: 17 passed outside the process-restricted sandbox. Includes one Ctrl-C, parallel durable draining, reuse ownership and HTTP 418 waiting.
- `cargo check --workspace --all-targets --quiet`, `cargo fmt --all -- --check`, `git diff --check`: passed.
- `cargo test --workspace --quiet`: final complete run passed outside the socket/process-restricted sandbox. Existing ignored tests remain ignored. An earlier run hit the existing observability duplicate-error test's 10ms timing assertion; isolated test, its 15-test suite serially, and the subsequent complete workspace run all passed. No unrelated infrastructure change made.
- Independent static reviewer: no critical/important findings. Actual source capability checked: compatible V3 policy, peer method/50/20 settings, continuous depth and fresh depth/bookTicker.
- Original joint, legacy wall, new wall candidate and training report SHA-256 values are unchanged.
- Old coordinator PID 33789 received one TERM only after its original ledger reported 28 predictions / 28 settlements / 0 pending. Owned PIDs 33813 and 34438 exited; source log confirms safe drain. Shared REST gateway PID 29583 preserved. Old data not deleted or rewritten.

## Live handoff, 2026-10-05 00:01 Asia/Shanghai

- `cargo build --release -p trading-research --bin fixed_joint_probability_oos` passed; release binary SHA-256 `ac9930d2bd3526c7e71540fa8004d69323e4f13e0dd4ec431d4a9a35fec8d26a`. Release `--validate-only` accepted the actual frozen V3 candidate.
- Started `TRADING_RUNTIME_ROOT=/Users/dongqing/trading_system bash scripts/start_v3_wall_joint_oos_live.sh` in a new visible Terminal window (3402). Coordinator 56009 owns source 56030 and recorder 56854; gateway 29583 reused, not owned.
- New paired identity file confirms candidate `2f8ae631e45ee7a6278d6cf66d7b729cd6aae3f4c8ec1841febe0f710deb1d53`, original `5ae59c796555cb8118b74a7617f21a84ce95887fc8dd518ee0053d0d4333ffa1`, evidence policy `v3_http_pre_cutoff_receipt.v1`, actionable false.
- Source warmed, depth continuous, compatible V3 policy with no rejection. Snapshot at 00:01:29 local reported depth age 118ms, bookTicker 248ms, aggTrade 306ms.
- New output `logs/v3_wall_joint_future_oos_v1`: input healthy, waiting next full window; zero predictions/settlements at handoff. Earliest planned T0 00:10, prediction approximately 00:13:01 and settlement 00:20, subject to admission. This is verified startup, not a claim that a real V3 prediction or OOS improvement has already occurred.
- Existing compact CLI, paired metrics, research/no-trade boundary, cold-wait and Ctrl-C ownership/drain behavior retained. No merge, push or sample reset performed.
