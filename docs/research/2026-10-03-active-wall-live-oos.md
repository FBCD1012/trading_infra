# Active Wall paired Future OOS

Research-only implementation. No collector stopped, no live OOS started by this change.

## Contract

- Original fixed M2/M3 + Path OOS remains the baseline and settlement owner.
- Optional `--wall-candidate` enables a separate paired prediction ledger; original CSV schemas are unchanged.
- Phase120 and phase180 Wall summaries are captured before the existing two-second deadline, using causal Wall snapshots and the same dynamic-Wall builder as the recorded training data.
- Shared `wall_measurements` and Wall feature projection preserve training feature order and proximity transformation. Online projection needs no outcome/terminal-price placeholders.
- A dedicated thread reads the local Wall HTTP endpoint with bounded timeout. A failed read, buffer overflow, unhealthy snapshot or Wall run/config change clears Wall history/phase eligibility; none of these weakens the original trade gates.
- Missing/stale wall or unavailable expert input returns original probabilities. Original probabilities and full enhanced three-class vector are recorded before settlement. Missed candidate deadlines are not backfilled; the paired report counts original predictions without a candidate separately.
- Forecast target remains original T0+600 seconds, predicted at phase180. It is not entry+10 minutes.

## Persistence and evaluation

Default root: canonical `logs/active_wall_joint_future_oos_v1/`.

Original ledgers stay at root. `wall_candidate/predictions.csv` stores sealed records, original/final vectors, route, source identities and the phase summaries. `wall_candidate/report.json` scores both on identical nonflat settled windows, with an additional active-Wall-only comparison, correction/harm counts, pending/flat/unavailable counts and unpaired-original count.

Recovery checks record checksums, candidate identity, original event joins and causal times. It never regenerates candidate forecasts for already recorded originals. The CLI mode is bound to the candidate file hash; removing or changing the candidate requires a new output directory.

CLI displays one final direction/probability with a route label, then paired Log Loss/AUC/UP Brier after settlement. Full original and final scores, including ECE and three-class Brier, remain in the report. Flat outcomes are counted separately, not silently treated as DOWN.

## Launch

While changes remain isolated in the worktree:

```bash
TRADING_RUNTIME_ROOT=/Users/dongqing/trading_system \
bash /Users/dongqing/.codex/worktrees/joint-wall-trade-rebuild/trading_system/scripts/start_active_wall_joint_oos_live.sh
```

Uses the canonical release `fixed_joint_probability_oos` binary and frozen bundle `artifacts/research/joint_active_wall_frozen_20261003_v1/model.json`.
The wrapper owns/reuses upstreams through the existing launcher. It does not demand a healthy wall before allowing the original joint model; unavailable wall means fallback. Binance REST cooldown and base-market health rules remain unchanged.

## Verification

- End-to-end synthetic market: original prediction → absent/active/missing-phase120/stale wall routing → paired persistence → recovery → original settlement → identical paired cohort.
- Late candidate publication refused; repeated event does not append again; record tampering detected.
- Wall poller shuts down on drop, including unavailable source.
- Launcher tests cover new argument forwarding, single SIGINT, owned-child cleanup, reused upstream preservation, failures and legacy mode.
- Release artifact validation is offline; these checks are not a completed real-market OOS run.

No full workspace test run or real-market stability soak is claimed for this batch.
