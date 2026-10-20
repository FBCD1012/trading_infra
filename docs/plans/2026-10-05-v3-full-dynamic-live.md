# V3 full-range dynamic live integration

User-approved scope: reuse the saved fold_06 trade_range_depth expert/gate and its matching M2/M3/Path/interactive joint. No fitting, collection restart, trading, deletion, or alteration of prior artifacts. Continue on the existing feature branch because the required range-depth and inference implementation is uncommitted there.

## Design

An immutable research bundle carries exact source JSON and hashes for matching bases, single joint, and dynamic family. A single interactive model is represented honestly, without manufacturing legacy no-path/additive models. Prospective windows must follow bundle freeze time. Old formats and launchers remain readable.

The existing JointOos freezes the same 103 label-free inputs (22 context + M3/M2/difference trade features). Reuse actual API receipt timestamps and certified range-depth projection for T0/M2/M3; missing or partial input preserves the matching original probability exactly. Poll failures/overflow invalidate affected windows. Persist selected phase evidence, source identity, weight and route. Aggregate range depth is not same-wall absorption evidence.

Reuse the existing paired settlement cards, metrics, trace, launcher ownership, REST cooldown and Ctrl-C handling. V3 defaults to a new bundle/output directory. No historical rows are presented as new Future OOS.

## TDD batches

1. Single-model base contract, absent no-path metric, exact 103 feature projection and causal trade-prefix tests; immutable bundle/hash/cutoff checks and historical golden parity.
2. Receipt-causal dynamic recorder, explicit fallback, restart integrity, deadline and same-run enforcement, paired display and metrics.
3. CLI and V3 launcher wiring, mocks for startup/readiness/signal cleanup, release validation, independent review and report.

## Acceptance / limits

- Frozen expert and gate unchanged; reproduce saved fold_06 predictions.
- Complete valid synthetic depth invokes the expert; partial/late/invalid depth cannot.
- No terminal label or post-M3 data in features.
- Old ledgers unchanged; new identities cannot mix with old output.
- Full-range source parity is a separate unresolved limitation. Integration does not establish actual 200bps completeness or historical/live equivalence and does not approve trading.

## Implementation and verification — 2026-10-05

The V3 launcher now defaults to the frozen full-range dynamic family and a separate `v3_full_dynamic_future_oos_v1` ledger. It reuses the shared launcher for REST cooldown, producer ownership, restart and graceful shutdown. No current collector was restarted and no prior sample, ledger or model was deleted or rewritten.

- The bundle embeds the original base, joint and expert/gate JSON bytes with pinned SHA-256 identities. There is no fit operation and no fixed 50/50 replacement.
- M2 and M3 each freeze their own 27 trade features. The 103 context/trade inputs plus 12 range inputs preserve the historical feature order. Intra-second trade paths are retained instead of approximating them with second-close prices.
- Depth receipts are selected causally at T0/M2/M3, with completeness, age, source/run and snapshot lineage checks. A poll failure clears pre-failure evidence; late/partial data cannot repair an earlier phase retroactively.
- Missing depth or missing trade features preserve the matching original joint probability exactly. Records expose the selected branch, learned weight, input rejection, phase evidence and `source_parity_verified=false`.
- Existing paired prediction/settlement cards and scores are reused, with dynamic-weight and range-input status. Predictions emit the structured Trace event `joint.dynamic.prediction_frozen`.
- Deadline crossing skips an uncommitted candidate rather than crashing the CLI. The batch receipt clock is read after draining the background poller, avoiding false future-data rejection.

Verification actually run:

| Check | Result |
| --- | --- |
| `cargo check --workspace --all-targets` | Passed |
| Research library tests, including the local frozen-artifact tests | 330 passed |
| `dynamic_wall`, `historical_dynamic_enhancement`, `live_range_depth` integration suites | 27 passed; 1 opt-in artifact test not run in this command |
| New `dynamic_joint_live` opt-in integration suite | 2 passed: all 401 saved holdout vectors/probabilities/weights reproduce exactly; a real September 30 Binance aggTrade ZIP reproduces all 27 trade features at each of M2 and M3 |
| Shared launcher mock lifecycle suite | 29 passed outside the process-inspection sandbox; no real market process started |
| Shell syntax and `git diff --check` | Passed |
| Workspace architecture suite | 166 passed, 2 pre-existing failures: old `historical_dynamic_enhancement` binary lacks observability initialization; direct console writes remain 382 versus the 376 baseline |

The full prediction → settlement → restart test uses synthetic qualified range depth with the real frozen model. This validates wiring and persistence, not natural 200bps coverage. Real full-range completeness and historical/live depth convention parity are still unverified. The target remains T0+10 minutes, not ten minutes after the M3 decision. Research only; no automated trade authority.

### Release artifacts

Both `cargo build --release -p trading-research --bin fixed_joint_probability_oos --bin freeze_dynamic_joint` and `cargo build --release -p trading_system --bin trading_system` completed successfully. The frozen model passed the release collector's `--validate-only` check.

- Frozen bundle: `artifacts/research/v3_full_dynamic_live_20261005_v1/model.json`.
- Bundle SHA-256: `5ca31bea55b13ab6dd366abde02e911f7ba0e97bdcf42b16999affe6807812c9`.
- Freeze time: `2026-10-05T10:35:28.727Z`.
- Release collector SHA-256: `5ec78acf804191856067c7d0653c30d68e9ea2b654336f2d463d044da57e4d62`.
- Selected gate is the unchanged fitted one-split tree with learned 0/1 leaves, not a manually imposed 50/50 blend. Dynamic does not mean its weight must be continuously valued.
- No new OOS ledger existed at validation time: the prospective run has not been started.

Launch after gracefully stopping an older collector if one is running:

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_v3_wall_joint_oos_live.sh
```

The launcher replaces only a matching output session and preserves shared services. It does not silently take over a different older OOS directory.
