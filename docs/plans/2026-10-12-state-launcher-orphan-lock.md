# State launcher orphan-lock repair implementation plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Restore the existing one-command collection/OOS lifecycle when an old collector is STOPPED, without deleting leases or weakening readiness.

**Architecture:** Prevent persistent shared gateways inheriting coordinator leases at their final exec boundary. Verify busy launcher-lock metadata against the actual process identity, tolerate the brief metadata publication interval, and re-evaluate external startup ownership while waiting. A dead owner with a still-busy inode is an explicit blocker, never evidence of preheat. Normal no-replace startup remains the final concurrency guard.

**Tech Stack:** Bash 3.2, Python standard library, existing supervisor and shared gateway; isolated no-network process tests.

## Evidence and limits

- Source report is STOPPED, last collector PID 25687 absent; coordinator PID 24991 absent.
- `lsof` proves shared gateway PID 25018 holds FD 10 for `continuous_depth_collection_v3/launcher.lock`; the kernel lock is still busy.
- The OOS v2 directory contains only operator.lock, no collection-launcher.log. Startup selected the reuse branch and never launched collection.
- Bash function-call `9>&-` can save the old descriptor under FD 10, then a background persistent child inherits it. Closing only FD 9 is insufficient.
- Existing dirty branch and untracked launchers are required; preserve all unrelated changes. No Rust/model rebuild, data rewrite, lock unlink, commit or push. Live gateway restart requires separate explicit approval.

## Steps

1. Add a real Bash function-redirection/daemon inheritance regression to `scripts/tests/test_gateway_fd_isolation.py`. Add orphan-lock, external-preheat-owner-exit and metadata-validation tests to `scripts/tests/test_continuous_state_launcher.py`. Run these tests and confirm failures.
2. At `scripts/start_binance_rest_gateway.sh` exec, use a small `scripts/lib/exec_clean_fds.py` helper to close every inherited descriptor above stderr, preserving PID, arguments, environment and standard streams. Fail closed if descriptor enumeration fails.
3. In `scripts/lib/continuous_state_launcher.py`, validate locked coordinator identity, retry the short publish race, and re-check owner/lock before normal no-replace cold startup. Do not point reused-source failures at a log that was never created. Keep valid external collectors, cooldown behavior, health checks and signal ownership intact.
4. Run `python3 -m unittest scripts.tests.test_gateway_fd_isolation scripts.tests.test_continuous_state_launcher scripts.tests.test_continuous_state_oos scripts.tests.test_fixed_joint_probability_live -v`; run Bash syntax/Python compilation and focused review. Only test-owned processes receive signals.
5. If explicitly approved, verify gateway PID/start time/executable/lock again, gracefully restart only that gateway with original config/cooldown storage, then prove the old lock is obtainable. Otherwise report that runtime blocker clearly. Hand back the existing startup command.

## Progress

- [x] Read-only root cause verified.
- [x] Red/green regression tests and implementation.
- [x] Lifecycle verification and review.
- [x] Approved runtime recovery or clear blocked handoff.

## Verification and recovery evidence

- The real Bash FD regression failed before the fix: the fake daemon retained the coordinator lease on FDs 3 and 10. The corrected final exec removes both and preserves daemon PID/stdio/config.
- Orphan-lock and external-preheat-exit tests failed before the fix, then passed. A malformed owner command also reproduced an AttributeError before explicit type validation was added.
- Lifecycle suite: 59 tests passed (`test_gateway_fd_isolation`, `test_continuous_state_launcher`, `test_continuous_state_oos`, `test_fixed_joint_probability_live`). After the review additions, all 22 launcher tests passed, including a newly added successful metadata-publication grace / >2-second valid coordinator preheat test.
- Bash syntax, Python compilation and scoped `git diff --check` passed. Focused read-only review found no Critical/Important issues; both minor suggestions were addressed.
- User explicitly approved restarting only the shared gateway. Reverified PID 25018, exact executable/start time/listener, FD 10 ownership, zero in-flight/queued requests and the original proxy before SIGTERM.
- Old PID 25018 exited gracefully. The first restart (PID 57991) passed immediate health but did not survive the tool session. Repeated the normal shared launcher in an independent session (no force-kill); final PID 58077 remained live with PPID 1 across a separate verification call, protocol `binance-rest-gateway-v2`, local health `ok`.
- Original collection launcher.lock remains inode 301483229, 756 bytes, SHA-256 `5bfb2cebc4ba6330c45691d52b7a34b7239e5277dd2dd6de0564754850a5fedb`, and can now be locked normally.
- Cooldown state file content remained byte-identical (SHA-256 `b31b18426e00a576529d28d20c18e0f9613fd897e865abf65456f7706d501dba`); no active cooldown. Original gateway log preserved; recovery logs: `logs/binance_rest_gateway_lock_recovery_20261012.log` and `logs/binance_rest_gateway_lock_recovery_20261012_detached.log`.
- Did not start collection/OOS, alter model/data, rebuild Rust, unlink locks, commit or push. Operator can resume with the existing `scripts/start_continuous_state_oos_live.sh` entrypoint.
