# State OOS 56 percent opportunity filter implementation plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Persist one shared 56% directional decision rule, suppress subthreshold opportunities in both CLI and decisions, and continue collecting every sample.

**Architecture:** The research decision layer evaluates the frozen final UP probability once: UP >= 0.56, DOWN (UP <= 0.44), otherwise no opportunity. Raw predictions, settlements and full-cohort scoring remain unchanged. Add a versioned decision field and separate selected-cohort statistics. The CLI projects authoritative current-session state; no old-model comparisons, no old predictions, no `观望`. Producer collection remains independent and running alongside OOS, with session growth visible.

**Tech Stack:** Rust research, existing frozen model and collector, Python/Bash operator supervisor, offline isolated tests.

## Scope and safety

User approved final-direction >=56% (inclusive), below-threshold hidden, no automatic orders, no deletion or filtering of training evidence. Keep frozen model/expert arithmetic, settlement T0+600s, gates and producer binary unchanged. Stay in existing dirty feature branch: required model/collector source is uncommitted and unavailable in a clean worktree. No merge, commit, user process restart or data rewrite.

Compile a new `continuous_state_filtered_oos` executable using existing release dependencies, leaving the running `continuous_state_future_oos` and producer executables untouched. Default operator output becomes `logs/continuous_state_future_oos_v2`; old directory remains immutable. Existing explicit output identities must still reject incompatible use.

## Tasks (test before implementation)

1. Add decision tests: UP/DOWN boundaries, just below 56% without rounding admission, 50%, invalid probabilities. Verify RED then implement deterministic rule (not model). Freeze protocol/policy in predictions and output identity; verify replay.
2. Add authoritative report projection tests: raw versus selected counts/metrics; session-only display; latest low-confidence result must not leave an earlier opportunity active; settled/expired/source-blocked prediction must not appear as a current entry. Old pending settlements still complete in the ledger. Expose collector report counters with explicit session deltas; missing counters remain unavailable and resets are explicit.
3. Add CLI tests: only selected directions, no old model/probability comparisons or `观望`; latest selected settlement has its own prediction; no terminal/nonterminal leakage of filtered directions; data collection counters visible. Move component CLI into a shared module with new thin executable entrypoint for safe rollout.
4. Update operator defaults and isolated launcher tests. Verify producer survives and keeps updating while OOS runs. New entrypoint uses same producer/model; run shell/Python checks, release focused Rust tests and new executable lifecycle tests. Build only the new binary, single job, no live restart.
5. Independent focused code review, final source/model/old-binary hashes, report verification and user handoff with one command. Keep no-trade status, all-sample and selected-sample scoring distinct.

## Verification commands

- `cargo test --offline --release -p trading-research --lib continuous_trade_gate -j1`
- `cargo build --offline --release -p trading-research --bin continuous_state_filtered_oos -j1`
- `python3 -m unittest scripts.tests.test_continuous_state_launcher scripts.tests.test_continuous_state_oos -v`
- Focused sealed-real-fixture test on temporary copies, never canonical samples.
- Scoped rustfmt/diff checks; `bash -n scripts/start_continuous_state_oos_live.sh`; Python compilation.

## Progress

- [x] Approved scope and read-only investigation.
- [x] Failing tests and minimal implementation.
- [x] Build, lifecycle/replay verification and independent review.
- [x] Operator handoff command prepared; current live processes deliberately not restarted.

## Verification evidence (2026-10-12)

- Watched boundary/session/collector/default-launcher/CLI tests fail before implementation. The heartbeat payload regression additionally failed with `heartbeat must not republish large phase evidence`; display transition tests initially failed for their missing implementation.
- Focused `continuous_trade_gate` unit tests: 17 passed, 3 fixture-dependent tests ignored.
- Two real sealed-input OOS tests explicitly enabled using window `1791756600000`: 2 passed. These check frozen inference, tamper rejection, prospective admission, durable replay, pending settlement after restart, session isolation and locks using temporary output copies only.
- Full `trading-research` library suite: 375 passed, 8 ignored. No workspace-wide result is claimed.
- Independent review identified time-only non-TTY expiry and terminal shutdown redraw gaps. Both repaired and re-reviewed; no remaining Critical/Important findings.
- No live process stopped or restarted. Original collector and OOS executables and frozen model SHA-256 remain unchanged. New executable and v2 output are isolated from them.
- New `continuous_state_filtered_oos` release executable built successfully; SHA-256 `8d2cd4bae9201073953abb1b98cb26cd716fd18384e3e752509fc4f0753b2e35`.
- Launcher + actual executable lifecycle suites: 19 passed, no skips. Covers collection continuing during OOS, cold start/reuse, readiness failures, duplicate locks, owned-child cleanup, Ctrl-C, and final STOPPED display. macOS PTY harness retains its slave descriptor until final output is drained; independently reproduced final-slave-close dropping unread bytes, without weakening the final-frame assertion.
- Bash syntax, Python compilation, scoped rustfmt and diff checks passed. The new executable's `--help` also succeeds.

## Operator handoff

The currently running v1 OOS has not adopted the new filter. Stop that OOS normally in its terminal, then run:

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_continuous_state_oos_live.sh
```

This uses the new executable and v2 OOS directory, reuses a verified healthy collector or starts the required collection pipeline, preserves old data, and never places orders. Only >=56% current-session opportunities show direction; all probabilities, training evidence and full-cohort evaluation remain retained.
