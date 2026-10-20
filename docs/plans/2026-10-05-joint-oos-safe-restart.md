# Joint OOS Safe Restart Implementation Plan

**Goal:** Re-running the joint OOS launcher gracefully replaces the existing session for the same canonical output directory, without deleting samples or stopping shared services.

**Architecture:** Keep the common Bash launcher and its existing owned-child cleanup. Add an advisory coordinator lease, acquired through an inherited descriptor, before gateway/warmup. Verify PID, process start time and command before requesting TERM; wait for the old coordinator/recorder to exit. Handle the already-running legacy launcher through its recorder PID lock and verified parent. Never unlink the recorder lock, force-stop an unidentified owner, or change model/ledger identity.

**Tech Stack:** macOS Bash 3.2, Python standard-library fcntl/process inspection, existing Python launcher integration tests. Continue in the existing development checkout; preserve pre-existing edits.

## Steps

1. Extend `scripts/tests/test_fixed_joint_probability_live.py`: realistic PID lock in the fake recorder; replacement waits for both old children, restart during cooldown, concurrent launches, foreign/stale PID, timeout, and preservation of ledger/reused upstream. Run new tests before implementation and record their failures.
2. Add a narrowly scoped `scripts/lib/joint_oos_restart.py` helper. Use an advisory lease held by the Bash coordinator (not business children), process fingerprints, bounded graceful wait, and explicit fail-closed errors. Support legacy recorder discovery without port-wide or name-wide killing.
3. Modify only `scripts/start_fixed_joint_probability_live.sh`: validate candidate first; acquire/take over coordinator lease before external dependencies; close inherited lease in service children; preserve signal cleanup and release lease on exit. V3 wrapper continues to delegate to this lifecycle.
4. Run focused restart tests, full launcher lifecycle tests, Bash syntax, diff check, and affected workspace checks. Do not change Rust behavior or rebuild model artifacts. Test fixtures use only their own temporary directories/processes; no network.
5. Inspect final diff and verify running service unaffected by tests. Supply the unchanged V3 start command. No commit/push or automatic live restart is needed to deliver the launcher change.

## Acceptance

- Same output: old coordinator and owned children finish cleanup before the replacement begins consuming.
- Shared gateway/reused source and different output sessions remain untouched.
- Cooldown/preheat has a coordinator owner even before the recorder lock exists.
- Simultaneous starts cannot create two writers. A competing takeover or timeout fails closed.
- Ctrl-C cancels waiting promptly; completed records and pending settlement state are never cleared.
- Already-running pre-change session can be safely replaced on the next user invocation.

## Implementation and evidence

- Added `scripts/lib/joint_oos_restart.py` and a coordinator-owned advisory lease. The takeover guard serializes simultaneous requests; service children do not inherit the lease. PID/start-time/command checks fail closed, and recorder locks are never manually deleted.
- Pre-lease migration drains the verified recorder first, before signalling the old coordinator. This avoids triggering the old recorder's force-after-grace timer. New coordinators opt into `PROCESS_STOP_FORCE=0`; the shared helper's default for other workflows remains unchanged.
- Canonical absolute-path re-exec preserves direct relative launcher invocations. Existing V3 wrapper and artifact/ledger locations are unchanged.
- Red tests reproduced duplicate recorder lock failures, duplicate cooldown coordinators, missing foreign-owner rejection, legacy path aliases, relative launch rejection, and premature force cleanup. Focused fixes subsequently passed.
- `cargo fmt --all -- --check`, `cargo check --workspace --all-targets --quiet`, and `cargo test --workspace --quiet` passed. Workspace test output: `/private/tmp/joint-oos-restart-dX6uUV/workspace-test.log`.
- Independent safety review identified the old forced-cleanup path and relative-argv compatibility; both were repaired with regression tests, and follow-up review found no remaining blocking issue.
- Additional out-of-scope check: `test_raw_path_model_live.py` inherits joint-only expectations from earlier changes and reports seven failures (wall/verbose arguments, cooldown waiting, quiet/drained admission, parallel shutdown). Its production launcher is unchanged here and does not implement those joint behaviors. New restart cases are explicitly scoped to the joint launcher. This is not a claim that every Python script suite passes.
- Read-only live target verification matched recorder `56854` and coordinator `56009`; gateway `29583` remains separate. No live restart, model change, ledger reset, merge or push was performed. The next user invocation performs the requested takeover.
- Final joint launcher suite: **29 passed** (124.319s); `start_services_script`: **79 passed**; fixed-joint shell configuration and shock-candidate shell lifecycle tests passed. Logs: `/private/tmp/joint-oos-restart-dX6uUV/launcher-test.log` and `/private/tmp/joint-oos-restart-dX6uUV/start-services-test.log`.
- Test-fixture correction: copying macOS `/bin/sleep` under a temporary executable name left three fixture PIDs (`91583`, `98576`, `23163`) in `UE` kernel exit-wait state. TERM and then exact-PID/exact-command-verified KILL were sent, but the entries remained at the last read-only check; do not claim they were reaped. Replaced this fixture with a symlink to the system executable; its focused test now passes in 0.243s without copying a signed binary. These are test substitutes, not the real gateway or OOS.
