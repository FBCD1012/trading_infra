# Multi-chain Training Progress Implementation Plan

**Goal:** Preserve the trade baseline, Wall and V6 bars and add independent dynamic-trade and continuous-radius training-sample bars, with a single shared-source launcher.

**Architecture:** ContinuousCollection derives extra counters from its existing sealed context/settlement records; no new admission rules, prediction changes, or old-record rewrites. The old shock CLI reads its versioned report as a display-only projection. A composition launcher starts the existing ownership-aware continuous launcher, then the old multi-chain launcher; only the latter renders the terminal.

**Tech Stack:** Rust research/serde, existing atomic JSON and terminal renderer, macOS Bash 3.2, Python unittest subprocess fixtures.

## Approved design and boundaries

- The user approved keeping all existing chains and adding two separately labelled bars. Count dynamic trade only when canonical context and non-flat settlement are valid; count continuous radius only when that same sample also has qualified three-phase depth. These are overlapping sets, never additive.
- 1000 is a display milestone, not an automatic stop/train/release threshold. Historical V6 stays distinct.
- Keep the dirty existing feature checkout: required research protocols are untracked here. No commits, clean worktree copying, merge, promotion, deletion, or live restarts during implementation.
- The new command may gracefully replace the same continuous output session when the operator runs it, using the existing safe launcher. It must reuse a shared source and stop only its owned children.

## Task 1 — Evidence-backed counters

Files: `crates/trading-research/src/continuous_depth_collection.rs`, collection tests.
1. Add failing tests for valid trade without depth, paired depth, flat/unavailable/context-rejected labels, pending, duplicate/restart replay, and unchanged sealed bytes.
2. Run the focused tests; observe the missing-counter failure.
3. Add additive report counters and explicit process/status fields. Preserve existing fields and sealed sample protocol.
4. Verify focused tests. Mark STOPPED in the final report.

## Task 2 — Multi-chain display projection

Files: new `collection_progress.rs`, `shock_candidate_oos.rs`, corresponding binaries/tests.
1. Test two independent bars, missing/old/stale/stopped reports, bounded report reads, milestones >1000, stable line clearing, and no heartbeat log spam.
2. Run failing tests, implement report reader plus renderer, then rerun.
3. Wire optional report argument into old CLI and script; no change to model/admission/settlement identity.
4. Keep progress visible when the old chain's input is unavailable, without treating that as new eligible data.

## Task 3 — Single command and ownership

Files: `scripts/start_multichain_collection_live.sh`, `scripts/tests/test_multichain_collection_live.py`.
1. Write subprocess fixtures proving collector-before-CLI order, ready report owned by the child, startup failure, timeout, no extra source, dependent exit, one Ctrl-C, and safe owned-only cleanup.
2. Observe failures, then compose existing launchers; collector stdout goes to its log, old CLI keeps the TTY.
3. Expose explicit paths; preserve standalone launchers. Do not fake readiness from an old report.

## Verification

Focused Rust tests; launcher unittest and Bash syntax; existing shock/fixed-joint terminal/lifecycle regressions; scoped rustfmt, workspace all-target check/test with existing baseline failures reported separately. Build the two affected release binaries, validate identities read-only, and request an independent read-only code review. No live process replacement without a separate operator start.

## Implementation and operator handoff

- Implemented additive `training_sample_progress.v1` counts in the existing collection report. Dynamic trade requires a complete finite canonical context and a valid non-flat settlement. Continuous radius is its subset with qualified depth. Reopening replays the current generation; sealed sample files are not rewritten.
- Existing baseline/Wall/V6 rendering remains; two optional rows are added. Missing, old, stopped, stale and depth-blocked reports are distinguished. Reading uses read-time rather than the earlier network-loop time. Report heartbeat alone does not cause noninteractive log spam.
- `scripts/start_multichain_collection_live.sh` composes existing collectors with one shared source. Only the old multi-chain CLI renders the panel. Collector messages remain in `logs/multichain_continuous.log`; preheat shows an in-place waiting line.
- Launcher leases cover both the OOS output and supervisor directory. Existing consumers/supervisors are detected before replacing the same-directory continuous collector. No existing process is killed for a collision. Service children do not inherit launcher leases.
- Ctrl-C delegates cleanup to the two existing coordinators in consumer-before-source order. It does not recursively wait for, or kill, the intentionally persistent shared REST gateway. The persistent-grandchild regression reproduced the incorrect exit status before this repair and passes afterwards.
- Independent read-only review completed; the duplicate-launch, clock-race, depth-status and shared-gateway findings were addressed and re-reviewed without remaining important findings.

### Usage

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_multichain_collection_live.sh
```

An already-running old multi-chain command must first be stopped in its own terminal. Same-directory standalone continuous collection is replaced gracefully through the existing restart helper. The new entrypoint has not been run against live feeds during this implementation.

### Verification evidence (2026-10-08)

- Focused Rust: 13 progress/library tests, 7 collection-report/terminal tests, 22 continuous-collection regressions, and 12 tests across the two affected binaries passed.
- Existing fixed-joint launcher/mode/PTY suites plus the initial composed-launcher fixtures: 43 tests passed. Final composed-launcher/lease/real-CLI PTY suites: 11 passed. One outer test backstop initially included both preflight and shutdown; it now waits for the failing child to start before timing its cleanup, without changing production readiness/shutdown deadlines.
- Real release CLI + local 503 fixture: displayed trade 31→32 and radius 8 in place despite the unavailable legacy input; restored wrap and released the runtime lock on SIGINT. No Binance connection was used.
- Both release binaries built; both production configurations validated read-only. `cargo check --workspace --all-targets -j2`, workspace formatting, shell syntax and `git diff --check` passed.
- Full workspace regression was also run. Network/process fixtures initially hit sandbox `Operation not permitted`; unrestricted infra tests, the 13 affected runtime HTTP/client tests and the foreground-process test were rechecked. The gateway startup fixture hit its short readiness deadline once under concurrent validation and passed when rerun alone.
- Known pre-existing architecture audit failures remain out of scope: `historical_dynamic_enhancement` lacks the required observability initialization; direct console writes total 382 against the frozen budget. No model, quality gate or business rule was changed to address these unrelated failures.
- No live restart, model promotion, sample deletion, history rewrite, git commit or push was performed.
- Full workspace run finished with exit 101: ten failed targets comprised sandbox-sensitive fixtures plus the two pre-existing architecture assertions. The affected permission failures were rechecked outside the sandbox as described above; this is not a claim that the initial all-workspace run passed. Final old-launcher contract rerun passed. Raw command logs and release binary SHA-256 hashes are retained in `artifacts/verification/multichain_progress_20261008/`.
