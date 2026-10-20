# Continuous state gate real Future OOS

User approved prospective real-market testing; research only, no trade.

Architecture: independent read-only consumer of the existing running continuous-depth
collector's sealed current-protocol records. Do not restart its producer, change models,
relax clocks, rewrite samples, or fit anything. This task builds on the current dirty
non-main branch: a fresh worktree would omit the approved uncommitted model and pipeline.

1. Test admission before implementing: process start must precede T0; decision must
   finish by T0+182s; model/base/producer hashes and phase projection must match;
   missing depth uses exact prior, not invented zero depth. Never read settlement
   during inference. Exercise malformed evidence, restart and late admission.
2. Add a small research module and separate binary. Pin the trained state gate,
   producer and original dependencies. Copy immutable evidence into prediction records.
   Atomically persist predictions before settlement. Resume only existing predictions;
   reject missed windows and preserve all pending settlement records. Single writer
   recoverable lock; stop promptly on SIGINT/TERM without touching the shared collector.
3. Report original / prior / new probabilities, radius, weight, route and matched
   outcomes. Separate all predictions from depth-eligible cohort; never show historical
   evaluation as new OOS. Compact event-only log, source report/data ages, no fake spinner.
   Stopped/stale upstream blocks new admission and eventually fails clearly.
4. Run focused tests plus research tests/checks and independent code review. Build only
   the new binary (one job). Start against the healthy existing collector in a new
   output directory, verify actual process and output identity, wait for a genuinely
   future decision/settlement if possible. Report exact observed counts and limitations.

The first entrypoint is explicitly an OOS sidecar requiring the already-running
multichain/continuous collector, not a self-contained market-source launcher.
Target: T0+600 seconds, not entry+600 seconds. No trade release.
