# Retired research modules

This inventory records research-only code removed during the 2026-08-17 project-structure
refactor. Historical data and generated artifacts are not removed with source retirement.

| Module | Last source commit | Protocol / responsibility | Replacement | Recovery |
| --- | --- | --- | --- | --- |
| `research::staircase_transition` and its dedicated tests | `15dd37f6741112b389ac4277e8f9027065329cd0` | Historical lifecycle-transition exploration; no supported CLI, configuration, runtime owner, or artifact reader | Current `features::staircase` facts and `SSE_LONG_CONT` / `SSE_SHORT_BREAK` Alpha rules retain the supported realtime behavior; shared research kernels cover chronological splits and probability evaluation | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |
| `scripts/start_research_session.sh` and its launcher test | `338730aae93838ad77c1216e293cc963993c1fa8` | Superseded single-watcher session launcher; no current README, configuration, supervisor, or start-script dependency | `scripts/start_all_strategy_research.sh` owns the supervised service, watcher, M2/M3 OOS, and cleanup lifecycle | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |
| `scripts/start_shadow_queue_research.sh` and its launcher test | `338730aae93838ad77c1216e293cc963993c1fa8` | Legacy shadow-queue-only supervisor; no current launcher or documented workflow dependency; the underlying shadow CSV remains an archived compatibility output | `scripts/start_all_strategy_research.sh` and the Kernel-owned runtime; shadow CSV configuration and historical readers remain intact | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |
| `research::crowd_entry_dual_shadow` health report, `crowd-entry-dual-shadow report`, and its dedicated report test | `338730aae93838ad77c1216e293cc963993c1fa8` | V5/V6 dual-shadow promotion report; no current launcher, configuration, artifact reader, or supported workflow after the M4/OOS path was retained; the live dual-shadow recorder and settlement compatibility tests are separate and remain | M4 future-OOS records and the current Crowd Entry runtime/dual-shadow recorder; no model or data files are deleted | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |
| `research::three_state_backtest`, `three-state-backtest` CLI, and its report template/tests | `338730aae93838ad77c1216e293cc963993c1fa8` | Historical three-state replay command with no current launcher or documented workflow; current as-of, edge, and freeze reports supersede its diagnostic output | `research::microstructure_edge`, `research::microstructure_asof_reversal`, and `research::microstructure_freeze`; state/markout CSV history remains untouched | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |

Retirement was allowed only after repository-wide reference checks confirmed that the removed
module was referenced solely by its two dedicated test targets. The live Staircase feature,
strategy rules, archived reports, model files, CSV/JSON data, and SQLite records remain intact.
