# Retired research modules

This inventory records research-only code removed during the 2026-08-17 project-structure
refactor. Historical data and generated artifacts are not removed with source retirement.

| Module | Last source commit | Protocol / responsibility | Replacement | Recovery |
| --- | --- | --- | --- | --- |
| `research::staircase_transition` and its dedicated tests | `15dd37f6741112b389ac4277e8f9027065329cd0` | Historical lifecycle-transition exploration; no supported CLI, configuration, runtime owner, or artifact reader | Current `features::staircase` facts and `SSE_LONG_CONT` / `SSE_SHORT_BREAK` Alpha rules retain the supported realtime behavior; shared research kernels cover chronological splits and probability evaluation | Restore from tag `pre-refactor-20260817` or revert the dedicated retirement commit |

Retirement was allowed only after repository-wide reference checks confirmed that the removed
module was referenced solely by its two dedicated test targets. The live Staircase feature,
strategy rules, archived reports, model files, CSV/JSON data, and SQLite records remain intact.
