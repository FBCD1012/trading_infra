# Research correctness followups

**Goal:** Enforce pre-settlement joint OOS admission, compare each metric against its own best baseline, then finish research CLI/path and prebuilt-report execution cleanup.

**Architecture:** Preserve frozen models and historical evidence. OOS admits new predictions only while their windows are open and settlement is absent; existing predictions can settle later. Training gates use independently minimal baseline metrics. No live process restart or historical-state rewrite.

## Sequence and verification

1. Add regression tests to `tests/ten_minute_joint_probability_live_shadow.rs` for post-start events arriving after deadline, boundary equality and already-settled events. Preserve existing delayed settlement test. Observe failures, then patch `live_shadow.rs`.
2. Extract per-metric baseline comparison in `training.rs`; test opposing M2/M3 metric rankings and ties before correcting selection.
3. Read historical `joint_probability_oos_state_v1.json`, count prediction times at/after settlement deadlines; save a separate audit report, never modify evidence or silently recompute headline metrics.
4. Follow up research help/runtime-root consistency and prebuilt report runners with isolated CLI and fake-binary launcher regressions. Keep model parameters and active processes unchanged.

## Acceptance

Focused regression tests pass; malformed/late new predictions do not enter OOS. Historical suspect records are identified without deleting them. Completion status must distinguish tested changes from remaining work.

## Implementation and verification

- OOS deadline/known-settlement regression reproduced before the fix. Deadline-minus-one is admitted; equality/late/known-outcome cases are rejected; existing late settlement remains supported.
- Opposing baseline rankings reproduced the old metric-selection error; comparisons now use independent minima.
- Separate read-only deadline audit: `2026-09-04-joint-oos-deadline-audit.md` (185 rows, zero deadline violations).
- Executable research help and parsing now exclude runtime/operations commands. The shared legacy enum remains for compatibility; this is not a full physical split of the historical parser types.
- Research entry honors `TRADING_RUNTIME_ROOT` and fails clearly for invalid roots.
- Watcher prepares its research binary before scheduling, then directly invokes it for reports. Explicit binary overrides are checked; dry scheduling and library-only mode do not build. Fake-binary tests cover output paths, failure capture, recovery and missing executables.
- Verified: 158 architecture tests, 9 CLI split tests, 11 joint OOS tests, 83 research-library tests and 75 launcher tests (336 total); workspace all-target/all-feature check, formatting check, shell syntax and diff whitespace check passed. Three pre-existing unused-import warning groups remain in the research dispatcher. Full workspace tests were not run.
- No training, artifact replacement, historical rewrite, process restart, release build, commit or push was performed by this batch. Existing live processes do not acquire these changes until a later rebuild/restart.
