# State OOS operator launcher implementation plan

> **For Claude:** Use superpowers:executing-plans to implement task by task.

**Goal:** Repair the approved one-command workflow: collection → readiness → frozen state OOS.

**Architecture:** A thin Bash entrypoint delegates lifecycle supervision to Python standard library code. Reuse the existing continuous-depth collector launcher (and its gateway/cooldown/depth warmup/shutdown). Reuse verified live collectors without taking ownership. The Rust OOS retains all model, causality, quality, settlement and immutable identity checks. No models, binaries, sample protocols, thresholds or old data change.

**Tech stack:** macOS Bash 3.2, Python 3, existing release Rust binaries.

Work in the current non-main dirty branch: the new OOS and its dependencies are uncommitted here and absent in a fresh HEAD worktree. Add isolated new launcher/test files; preserve other changes. No commit/merge/restart of user services requested.

## 1. Reproduce before implementation

Create `scripts/tests/test_continuous_state_launcher.py`. Isolated workers only, no Binance network. Exercise stopped/stale source, cold startup order, fresh report with stale receipts, verified external reuse, duplicate launch, failed child, SIGINT during warmup/running, shared-source preservation and shutdown status.

Run `python3 -m unittest scripts.tests.test_continuous_state_launcher -v`: must fail because the operator entrypoint does not exist, not because fixtures are broken.

## 2. Compose, never replace implicitly

Create `scripts/start_continuous_state_oos_live.sh` and `scripts/lib/continuous_state_launcher.py`. Pin current model/source/output defaults. Check source process identity and freshness before OOS launch. Add opt-in `--no-replace` to the existing collector launcher/restart helper, so concurrent startup cannot stop another collector. Retain default legacy restart behavior unchanged.

Use persistent advisory operator lease; never unlink locks. Refuse an already running OOS before starting upstream. Start only the continuous collector, not the shock/multichain strategy. Send TERM to owned coordinators, wait for exit, report failure on timeout or abnormal return, never KILL writers. Keep reused external producers untouched. Display bounded startup progress and surfaced causal errors from owned upstream logs.

## 3. Verify and review

Run new isolated tests, existing fixed-joint lifecycle tests and real sidecar lifecycle test. `bash -n` new/changed shell, Python compile, scoped diff check. Independent lifecycle review. Do not rebuild Rust merely for a launcher fix: binary identity and the two existing real OOS settlements must stay unchanged. Deliver tested single command; do not start collection automatically because user intends to restart it themselves.

## Delivered entrypoint and verification

```bash
cd /Users/dongqing/trading_system &&
TRADING_RUNTIME_ROOT="$PWD" bash scripts/start_continuous_state_oos_live.sh
```

The operator entrypoint owns only its newly started continuous collector coordinator and OOS. Existing external collectors are reused and never stopped; it does not start the shock/multichain strategies. One Ctrl-C requests durable shutdown. Startup source logs are in `logs/continuous_state_future_oos_v1/collection-launcher.log`.

Review added two explicit protections: `--no-replace` also prohibits replacing an incompatible shared REST gateway; reused collectors in REST cooldown obtain bounded local gateway deadline evidence and receive a post-cooldown warmup budget. These do not relax market-data quality or OOS clocks.

Verified: 18 operator/real-sidecar isolated tests passed (including read-only local fake gateway cooldown); original fixed-joint suite 35 tests passed, plus the newly added real-script no-replacement regression. Shell syntax, Python compilation, scoped diff checks and actual collector `--validate-only` passed. Independent review has no remaining Critical/Important findings. Rust binary/model hashes and the original two settled OOS records were preserved. No real market restart or full workspace rebuild was performed in this launcher-only repair.
