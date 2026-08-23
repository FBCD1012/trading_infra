# Project-structure refactor baseline and progress

## Recovery point

- Annotated tag: `pre-refactor-20260817`
- Tag object: `a9972c1d128f64d02bce7c05e842d24e6b18d93f`
- Peeled source commit: `338730aae93838ad77c1216e293cc963993c1fa8`
- Source commit description: `fix: silence M4 OOS metric dumps`
- Baseline `config.yaml` SHA-256: `bb613c2f6f4b15e38c341ccff8315706e656419468c6bd905048af0e5869dda6`
- Baseline release `trading_system` SHA-256: `295e55c47f1ecb175e5c305e69e9ba2301df52c30bf4b70154a2153fb86bec7d`
- Isolated branch: `codex/project-structure-refactor`
- Isolated worktree: `/Users/dongqing/trading_system/.worktrees/project-structure-refactor`

The pre-refactor tag is the source recovery boundary. Database and research data recovery is
handled separately so that rolling back code cannot delete newer samples.

## Runtime and database freeze

- Trading, Liquidity, Polymarket, Crowd Entry, OOS and supervisor processes were stopped before
  database maintenance.
- Port `8787` and the known research/service process patterns were checked after shutdown.
- SQLite backup:
  `/Users/dongqing/trading_system/artifacts/runtime_resets/20260817_project_structure_refactor/settlement_control_pre_refactor.sqlite3`
- Backup size: approximately 26 GiB.
- The immutable backup opened successfully and returned `quick_check=ok`.
- The original database was maintained offline with seven-day retention and batches of 1,000
  records. The command created the acknowledged-result, shadow-comparison and foreign-key
  cascade indexes, deleted 2,099,680 terminal acknowledged tasks, deleted 0 shadow comparisons,
  checkpointed WAL with `busy=0`, and completed with `quick_check=ok`.
- Post-maintenance read-only audit reported 1,684,316 acknowledged tasks, 723 armed tasks, zero
  unacknowledged results, 3,674 retained shadow comparisons, and zero acknowledged results older
  than seven days. All four maintenance indexes are present.
- Compaction is not authorized unless free-space policy passes. With only 36–43 GiB free during
  this phase, `VACUUM` must remain skipped.

## Frozen external contracts

No schema or path migration is authorized in this refactor. The following configured artifact
locations remain compatibility boundaries:

- Crowd Entry joint path: `artifacts/crowd_entry/joint_path_v6.json`
- M0 internal model: `logs/ten_minute_m0_internal_model_v1.json`
- M0 Poly challenger: `logs/ten_minute_m0_poly_challenger_v1.json`
- Poly Markov model: `logs/poly_markov_model_v3.json`
- Cross-market fusion model: `logs/cross_market_fusion_model_v3.json`
- Ten-minute fair model: `logs/ten_minute_fair_model_v3.json`
- Ten-minute feature version: `ten-minute-context-v4-anchor`

CSV headers, JSON field names, SQLite schema, frozen model identities and fixed-seed model output
remain guarded by the existing full workspace tests and the added architecture tests.

## Legacy pending inventory

The six explicit production legacy-pending paths were inspected after shutdown:

- `logs/ten_minute_pricing_pending_v4.json`
- `logs/poly_two_leg_pending_v3.json`
- `logs/cross_market_probability_pending_v1.json`
- `logs/alpha_context_markouts_v4.csv.pending.json`
- `logs/alpha_paper_settlements_microstructure_v4.csv.pending.json`
- `logs/microstructure_markouts_v4.csv.pending.json`

None existed at the audit point. Therefore there is no legacy JSON payload to move or delete.
Kernel-owned SQLite tasks are not legacy pending files and must survive the refactor.

## Measurement status

- Plan baseline: approximately 120,476 non-test source lines.
- Release target: at most approximately 90,350 non-test source lines.
- `python3 scripts/refactor_metrics.py --baseline pre-refactor-20260817` is now the stable audit
  command. Metric protocol `refactor-source-metrics.v1` counts physical Rust lines under `src/`
  and `crates/`, keeps comments, and excludes standalone test paths/files plus conventional inline
  `#[cfg(test)] mod tests` blocks. Keeping comments prevents documentation deletion from appearing
  as production-code improvement.
- The reproducible audit currently reports 115,056 production lines versus 120,894 at the recovery
  tag, a reduction of 5,838 lines. It reports 147,087 total physical Rust lines versus 151,795 at
  recovery, a reduction of 4,708 lines. Ownership modules intentionally add a small number of
  routing lines; this is accepted only when they materially reduce a mixed-responsibility owner.
- Files above the default 800-line production threshold decreased from 43 to 21. This remains far
  above the desired end state and is now emitted as a path-by-path JSON list by the audit command.

The approximately 90,350-line release target remains unmet. Final approval must rerun this exact
metric protocol against the recovery tag and release commit; raw Git deletion counts are only a
secondary progress signal.

## Completed reversible batches

1. Shared managed CSV storage.
2. Shared binary probability diagnostics.
3. Shared OOS locking and identity hashing.
4. Kernel-only settlement configuration and delivery adapters.
5. Initial `trading-core`, `trading-infra`, `trading-research` and `trading-runtime` workspace
   boundaries.
6. Dedicated `trading_research` binary plus one-version compatibility forwarding.
7. Shared OOS launcher supervision.
8. Retirement of the unowned Staircase transition exploration, with a separate recovery record.
9. Runtime settlement dispatch now routes through Kernel ownership; the service panel reports
   `KERNEL` instead of a hard-coded legacy label.
10. Legacy Alpha paper and Alpha context writers are retained for adapter-equivalence tests but
    excluded from production compilation where they are no longer called.
11. Ten-minute pricing keeps the live context-to-Kernel sampling path, while its legacy/shadow
    pending queue, per-trade settlement loop and recovery helpers compile only for historical
    compatibility tests.
12. Poly two-leg keeps probability-channel construction and Kernel task registration in production;
    its legacy per-price/per-trade markout queue and recovery helpers compile only for compatibility
    tests.
13. Microstructure keeps sample capture and Kernel horizon registration in production; its legacy
    pending markout queue, checkpoint/reconciliation and shutdown recovery compile only for tests.
14. Paper CSV/pending quarantine and writer helpers are now test-only compatibility support; the
    production path retains Kernel registration and the frozen artifact schema.
15. Retired the superseded single-watcher research session launcher and shadow-queue-only launcher;
    the underlying shadow CSV configuration and historical readers remain available.
16. Retired the unowned V5/V6 dual-shadow health-report CLI and report module. The live dual-shadow
    recorder, settlement payloads, and compatibility tests remain because they are separate runtime
    responsibilities.
17. Retired the old three-state replay command and its archive template; current edge, as-of, and
    freeze reports remain the supported microstructure research surfaces.
18. Replaced the standalone full fusion-validation module with a focused Poly two-leg benchmark
    helper, preserving the benchmark feature mapping and fit loop used by the active report.
19. Retired the one-time legacy-pending archive copier after the offline reset verified that all
    six known paths were absent; the Kernel SQLite health path and explicit historical readers
    remain, and no data or reset archive was deleted.
20. Moved the shared probability diagnostics and OOS locking/hash primitives into
    `trading-core`. The root realtime package now depends only on core/infra/runtime; the
    `trading-research` crate keeps a compatibility re-export for one release, and the research
    implementation files were removed rather than duplicated. Fixed input/output behavior is
    covered by the existing shared metric, OOS, and architecture tests.
21. Removed the production `research::microstructure` module after proving it had no runtime,
    configuration, launcher, or artifact-reader references. Its full implementation now lives
    under `tests/support/` for the two ignored historical research suites, so no test assertion
    or fixture behavior was deleted.
22. Narrowed the one-release `trading-research` compatibility crate to only `trading-core` and
    `trading-infra`; duplicate direct metric, JSON, and hashing dependencies were removed and
    the architecture test now guards that boundary.
23. Replaced duplicate M0 dataset and Lead5m SHA-256 helpers with the shared OOS identity kernel;
    serialization bytes and artifact hashes remain unchanged, while the two research paths no
    longer carry private hashing implementations.
24. Reused the same shared hash primitive for fixed-window M4 dataset/model/training artifacts
    and Path Risk structural sweeps. These changes are byte-equivalent compatibility rewrites:
    no schema, seed, or model identity value changes, and no duplicate `sha2` implementation
    remains in those paths.
25. Reused the shared prefixed SHA-256 primitive for M3 calibration artifacts and M4 source-file
    and recovery identities. The exact serialized bytes and `sha256:<hex>` protocol values are
    unchanged; the model-specific modules no longer own duplicate digest formatting.
26. Reused the shared raw SHA-256 hex primitive for M0 model versions, M2 model versions, and M2
    dataset source identities. The M2 short-version truncation still uses the same first 12 digest
    bytes, and all model/data identity strings remain byte-equivalent.
27. Reused the shared serialized SHA-256 primitive across the remaining M4 dataset, dual-head,
    phase-structure, baseline, and report identity helpers. The JSON serialization call remains
    at the same boundary and all `sha256:<hex>` values are protocol-compatible.
28. Reused shared SHA-256 helpers for Path Risk dataset files, serialized training identities,
    L2 sweep IDs, and shape-calibration identities. Raw versus prefixed output conventions remain
    unchanged, and the Path Risk dataset/training/sweep regression suites pass.
29. Added an order-preserving shared segmented SHA-256 helper and migrated Crowd Entry joint-path
    artifact/protocol identity construction. The field order, little-endian cutoff bytes, and
    serialized feature/config payloads are unchanged; a shared-kernel regression locks this down.
30. Removed redundant `sha256:` formatting in Lead5m OOS and the trivial Path Risk Future OOS
    forwarding wrapper. The append-only prefix verifier remains incremental and unchanged; the
    Lead5m and Path Risk future-OOS regression suites pass.
31. Removed the duplicate Crowd Entry joint-path JSON atomic writer from `main/dispatch.rs` and
    routed it through the shared durable JSON storage kernel. Pretty formatting, trailing newline,
    parent creation, replacement semantics, and sync durability are now covered by the shared
    storage implementation; joint-path CLI and architecture tests pass.
32. Replaced the Path Risk dispatch JSON writer with the shared atomic pretty writer while keeping
    its explicit no-overwrite guard and no-trailing-newline output contract. Path Risk CLI, sweep,
    structural-sweep, and architecture tests pass.
33. Routed Path Risk Future OOS JSON updates through the shared atomic pretty writer, while keeping
    its replace/no-replace guard. The custom byte writer remains only for append-safe CSV creation,
    and Future OOS regression tests pass.
34. Extracted the M2/M3, M4, and Path Risk command implementations from the top-level dispatcher
    into a ten-minute-owned command module. The top-level dispatcher fell from 4,493 lines to 2,924
    lines without changing CLI names, arguments, output, model calls, or persistence behavior.
35. Added the reproducible `refactor-source-metrics.v1` audit and a regression test that evaluates
    both the current worktree and the frozen recovery tag. Code-reduction and oversized-file claims
    no longer depend on an undocumented one-off counting pass.
36. Extracted Crowd Entry joint-path build, validation, publication checks, CSV parsing, provenance,
    and durable artifact writes into a dedicated command module. Existing build/validate CLI tests
    and the full fixed-protocol regression remain unchanged.
37. Extracted generation archive and offline Settlement trace/check/maintenance commands into an
    operations-owned module. The top-level dispatcher is now 2,305 lines; archive verification,
    retention safeguards, database checks, output text, and start-after behavior are unchanged.
38. Extracted M0 training, canonical dataset construction, Lead5m dataset construction, and Lead5m
    Future OOS into one M0 research-command module. The live M0 probability monitor deliberately
    remains runtime-owned; model fitting, validation gates, artifact paths, and CLI output did not
    change.
39. Extracted ten-minute pricing reports, Poly two-leg reports, cross-market fusion updates, and
    ten-minute candidate updates into a research-report module. The top-level dispatcher is now
    1,161 lines, while both extracted command modules remain below 600 lines.
40. Extracted Crowd Entry runtime, strategy runtime, Liquidity client/server, Polymarket collection,
    and the live M0 probability monitor into a 122-line runtime command module. Runtime output-mode
    validation remains shared with the existing CLI tests and no service behavior changed.
41. Extracted backtest, optimization, ruleset, risk, governance, SLO, replay, Ops, and daily-report
    commands into a 252-line governance module. Network-backed backtest behavior and all offline
    report formats remain unchanged.
42. Extracted Microstructure Edge, as-of reversal, freeze updates, and Alpha Context Edge into a
    468-line research command module. The top-level dispatcher is now a 395-line router, down from
    4,493 lines before command-family extraction, and the oversized-file count dropped to 41.
43. Split Crowd Entry runtime path/input helpers and probability lifecycle persistence into
    dedicated 561-line and 304-line modules. The production owner in `runtime.rs` fell from roughly
    2,516 to 1,669 lines; fixed-seed probability behavior, persistence schemas, CLI output, and the
    full workspace regression suite remain unchanged. The small net line increase records explicit
    ownership and an architecture guard rather than duplicated behavior; at that checkpoint,
    further lifecycle extraction was still required to meet the 800-line target.
44. Split Crowd Entry snapshot evaluation and joint-path/dual-shadow state processing into
    dedicated 452-line and 405-line modules. Their inherent `RuntimeState` methods preserve the
    original call graph and floating-point operation order; the main production owner fell to about
    820 lines and the complete workspace regression remained green.
45. Isolated Crowd Entry market-event forwarding, latest-value mailbox handling, event conversion,
    and open-interest history updates in an 88-line ingestion module. The main runtime production
    owner is now below the 800-line policy threshold, reducing oversized production files from 41
    to 40. No stream timing, reconnect message, model input, schema, or strategy behavior changed.
46. Split Crowd Entry settlement resolution into a 384-line current-protocol resolver, a 258-line
    task-draft builder, and a 222-line legacy-compatible scorer. Public function paths remain
    available through compatibility re-exports; identity checks, signal-relative horizon checks,
    path classification, directional scores, payload schemas, and floating-point operation order
    are unchanged. The 27 focused settlement tests and full workspace regression passed.
47. Split the remaining Crowd Entry Settlement Adapter/Runtime ownership into a 164-line legacy
    runtime, a 660-line Monte Carlo/joint-path/dual-shadow runtime, and a 285-line contract/CSV
    delivery runtime. The main settlement production owner now contains only constants, protocol
    data structures, module wiring, and compatibility exports at roughly 315 lines. The oversized
    production-file count fell from 40 to 39; Kernel registration, retries, acknowledgement,
    restart idempotency, CSV headers, field order, and result schemas remain unchanged.
48. Split the 2,286-line M3 v3/v3.1 calibration owner into a 782-line public fit/calibration module,
    a 460-line numerical fitting kernel, a 186-line Future OOS lifecycle, and a 460-line Future OOS
    report/persistence module. The protocol/type owner is now 434 lines and the oversized-file count
    fell from 39 to 38. The v3/v3.1 calibration integration suites and full workspace regression
    passed; probability clipping, nested folds, optimization order, artifact hashes, OOS gates,
    bootstrap intervals, state files, and public function paths remain unchanged.
49. Split the roughly 2,200-line M0 dataset owner into a 413-line protocol/type owner plus focused
    artifact (437 lines), quality (344 lines), microstructure (294 lines), SQLite reconciliation
    (565 lines), and admission (182 lines) modules. The oversized production-file count fell from
    38 to 37. The 11 focused dataset-builder tests and full workspace regression passed; dataset
    schemas, source validation, reconciliation policy, floating-point order, and public function
    paths remain unchanged.
50. Split the 1,677-line Path Risk Future OOS owner into a 128-line protocol/configuration owner
    plus lifecycle (423 lines), runtime-event (454 lines), persistence (532 lines), reporting
    (58 lines), and locking (103 lines) modules. The oversized production-file count fell from 37
    to 36. Five focused Future OOS tests, six Path Risk CLI tests, architecture checks, workspace
    checks, and the full workspace regression passed. Fixed-phase inference, structural candidate
    handling, settlement coverage, CSV/JSON schemas, identity hashes, and restart locking remain
    unchanged.
51. Split the 1,572-line ten-minute research dispatcher into a 10-line router and three command
    owners: M2/M3 (456 lines), M4 (511 lines), and Path Risk (609 lines). The oversized
    production-file count fell from 36 to 35. Architecture checks, the three focused CLI suites,
    workspace checks, formatting, and the full workspace regression passed; command names,
    arguments, output text, exit behavior, model calls, and persistence paths remain unchanged.
52. Split the 1,488-line Crowd Entry production display owner into a 42-line compatibility owner
    plus status (99 lines), failure review (137 lines), contract card (682 lines), settlement card
    (264 lines), and evidence/advice (287 lines) modules. The 840-line inline test suite moved to
    an adjacent test-only module without deleting assertions. The oversized production-file count
    fell from 35 to 34. Twenty-one display tests, failure-pattern and joint-path observability
    suites, workspace checks, formatting, and the full workspace regression passed; probability
    decisions, direction labels, numeric formatting, and terminal output text remain unchanged.
53. Split the 1,454-line Lead5m Future OOS owner into a 313-line protocol/type owner plus report
    (519 lines), lifecycle (254 lines), persistence/audit (256 lines), and admission (128 lines)
    modules. The oversized production-file count fell from 34 to 33. Fifteen focused Future OOS
    tests, seven M0 CLI tests, architecture checks, workspace checks, formatting, and the full
    workspace regression passed; score gates, block bootstrap, frozen thresholds, rejection
    reasons, event hashes, CSV/JSON schemas, and public function paths remain unchanged.
54. Reduced three remaining oversized owners by separating Liquidity microstructure CSV and shadow
    queue responsibilities, Crowd Entry path-estimate support, and Path-Shape calibration
    persistence. The Liquidity owner's two inline persistence tests moved to its adjacent test
    module without deleting assertions. The oversized production-file count fell from 28 to 25;
    the reproducible audit now reports 114,226 production lines versus 120,894 at the recovery tag.
    This batch does not count test relocation as implementation reduction. Focused microstructure,
    fixed-path, calibration, architecture, workspace-check, formatting, and full workspace tests
    passed; probability arithmetic, thresholds, schemas, serialized bytes, and public routes are
    unchanged.
55. Extracted Poly Two-leg CSV field construction and M2/M3 live-shadow terminal-event persistence
    into adjacent focused modules. The oversized production-file count fell from 25 to 23; the
    reproducible audit now reports 114,246 production lines versus 120,894 at the recovery tag.
    This boundary-first batch adds 20 production lines for explicit module ownership rather than
    claiming a net line reduction. Focused Poly Two-leg, M2 live-shadow, architecture, workspace
    checks, formatting, and the full workspace regression passed; CSV fields and order, terminal
    deduplication, file-sync behavior, model arithmetic, protocols, and public output are unchanged.
56. Physically moved M2/M3/M4, Path Risk, M0/Lead5m, Alpha Context, Cross-market, Microstructure,
    candidate-mining, and joint-path research ownership into `trading-research`; moved shared
    inference and probability contracts into `trading-core`; and moved exchange, storage, archive,
    and feed infrastructure into `trading-infra`. Architecture tests enforce core -> infra ->
    runtime/research dependency direction and prohibit runtime from depending on research.
57. Moved Liquidity display, monitor, health, level calculation, wall state, snapshots, ingestion,
    reconnect, bootstrap, mutable state, open-interest refresh, watch lifecycle, driver policy,
    depth-delta classification, and the main event driver into `trading-runtime`. Dynamic settings
    remain supplied through explicit policy adapters; no threshold was made static. The root
    Liquidity engine owner is now a thin compatibility shell.
58. Removed the executable Settlement three-state ownership type and every production
    `settlement.mode(...)` decision. The one-release `settlement.lanes` compatibility shell still
    serializes the frozen seven-field schema, accepts omitted fields as Kernel, and rejects
    `legacy` or `shadow` while loading. Historical adapter-equivalence tests retain test-local
    fixture modes, but production configuration and runtime can only execute Kernel settlement.
59. Moved the live M0 runtime-state reader, terminal formatter, and monitor loop out of
    `trading-research` into `trading-runtime`. The realtime command no longer calls a research
    implementation; its seven CLI/model-state regressions preserve the exact status wording,
    validation labels, stale-data handling, and read-only monitor behavior.
60. Gave the default `trading_system` binary a dedicated Runtime/Operations router. Known research
    commands are still forwarded before argument parsing, while only `trading_research` includes
    the full research dispatcher. Path-alias identity moved into `trading-infra` so both command
    and test code use one implementation. This boundary batch adds routing lines and is not
    counted as net reduction; the next batch must remove the root research compatibility
    dependency to realize the binary-source reduction.
61. Made the root `trading-research` dependency optional behind the `research-cli` feature and
    required that feature for the `trading_research` binary. A default `trading_system` build now
    reaches only `trading-core`, `trading-infra`, and `trading-runtime`; integration tests import
    research contracts from their real owning crate instead of keeping the compatibility facade
    compiled. Research launchers explicitly build the feature-gated binary, while the M0 live
    monitor launcher correctly uses the runtime binary. Architecture, launcher, forwarding, and
    full workspace all-feature regressions pass without changing model arithmetic or file schemas.
62. Moved the archive-aware Settlement CSV reconciliation owner from the private App tree into
    `trading-infra::settlement_csv`. All six CSV-delivering Kernel adapters, active sample
    collectors, and historical adapter-equivalence fixtures now share the same lazy delivery ID
    index and compressed/legacy archive reader. The 328-line App owner was deleted, the infra
    implementation retains all four focused recovery/idempotency tests, and an architecture test
    prevents a second App implementation from returning. External CSV paths, headers, composite
    keys, gzip handling, and delivery behavior are unchanged.
63. Added one failure-safe `CsvDeliveryIndex::deliver_once` lifecycle and migrated all six App
    Kernel CSV adapters to it. A key enters the in-memory delivery index only after its lane-specific
    write, rotation, recorder, or late-observation callback succeeds; failed writes remain retryable,
    and duplicate deliveries skip the callback. Crowd Entry adapters also share the canonical
    silent delivery receipt constructor. Focused failure/retry, App, Crowd Entry, end-to-end
    settlement, architecture, and full workspace regressions pass. This batch is deliberately a
    small net production reduction rather than a line-count claim; its value is removing six
    subtly different idempotency control flows before the larger adapter-template consolidation.
64. Replaced the repeated lane/adapter-version/result-version methods in all nine production
    Settlement adapters with one object-safe `SettlementAdapterContract`. Dispatcher lookup keeps
    using the same public methods, now derived from the immutable contract; adapter-specific
    resolution and delivery remain independent. Acceptance, dispatcher, and trace fixtures use the
    same contract API, and an architecture gate prevents production adapters from restoring three
    parallel metadata implementations. Focused Settlement/Crowd Entry and full workspace
    all-feature regressions pass with unchanged registration namespaces and protocol versions.
65. Added typed `decode_payload` and `decode_result` entry points to stored Settlement artifacts
    and migrated every production App and Crowd Entry adapter plus pending-task recovery to them.
    Decode errors now identify the frozen payload/result protocol and settlement ID instead of
    relying on nine manually maintained context strings. An architecture gate rejects direct
    result JSON decoding in production adapters, and malformed-artifact tests prove both protocol
    and identity remain visible. Full all-feature regression passes; schemas and serialized bytes
    are unchanged because only the read path and error context were consolidated.
66. Moved CSV row-width enforcement into the shared `trading-infra` managed CSV append path for
    both single-row and batch writes. Validation runs before managed header creation or rotation,
    so malformed rows fail closed without mutating the target file. Removed four adapter-local
    width checks and the Poly two-leg sample-local check; all remaining Settlement lanes and other
    managed CSV callers now receive the same protection automatically. Compression retention stays
    in Storage Maintenance rather than being folded into a second append abstraction. Managed CSV,
    App, Poly replay, Settlement end-to-end, architecture, and full workspace regressions pass.
67. Added one typed Settlement payload-resolution entry point and migrated all six App Kernel
    adapters plus the three Crowd Entry Monte Carlo adapters to it. Protocol-aware payload decoding,
    lane-specific domain resolution, and result serialization now execute in one fixed order;
    delivery, notifications, SLO handling, CSV schemas, and model-specific validation remain with
    their lane owners. Crowd Entry pending-task recovery deliberately retains direct contextual
    decoding because it reconstructs pending domain state rather than resolving evidence. An
    architecture gate prevents adapter implementations from restoring parallel decode/serialize
    flows. The batch removes eight net production lines, and focused Settlement/Crowd Entry tests
    plus the full all-target/all-feature workspace regression pass.
68. Physically moved the Settlement domain and execution owners out of the root crate. Immutable
    lane, identity, state, task, trade, and evidence types now live in `trading-core`; SQLite schema,
    store, Kernel, dispatcher, adapter contract, maintenance, health, shadow compatibility, and
    trace handling now live in `trading-infra`. The root `trading_system::settlement` path is a
    one-line compatibility facade, so existing App, Crowd Entry, tests, and external Rust callers
    retain their public path while the root owner falls by 2,466 production lines. The core crate
    remains free of SQLite and higher-layer dependencies. `SettlementLane::parse` now derives from
    the canonical `ALL`/`as_str` mapping instead of maintaining a second seven-string match. The
    batch reduces total production source by four lines, preserves every SQL/schema/state-machine
    behavior, and passes all-target/all-feature workspace tests.
69. Moved Archive bundle creation and verification, manifest schemas, idle-process and SQLite
    safety checks, and transactional move journals into `trading-infra`. Root Archive now retains
    only project-config inventory construction and command orchestration, while its existing public
    types and verification entry point remain source-compatible through direct re-exports. Removed
    the redundant verification wrapper and added a physical-ownership architecture gate. The batch
    reduces total production source by one line without changing archive layout, hashes, database
    checks, process detection, or recovery behavior; focused Archive tests and the full
    all-target/all-feature workspace regression pass.
70. Added one `trading-infra` transaction for publishing a new artifact directory and migrated the
    Path Risk L2 sweep, shape calibration, and structural sweep to it. Target-exists rejection,
    temporary-directory collision handling, population-failure cleanup, and final same-filesystem
    rename now have one owner. Model validation, candidate layout, JSON schemas, filenames, durable
    per-file writes, and all existing operational error text remain unchanged. Four direct behavior
    tests and an architecture gate prevent the three research callers from restoring private
    rename/cleanup flows. The batch removes nine net production lines.
71. Unified the idempotent dataset-directory publication used by M0 Core and Lead5m. Both builders
    now share byte-for-byte directory comparison, same-content reuse, different-content rejection,
    post-publish verification, failed-staging cleanup, artifact-ID validation, and collision-safe
    staging names. Model-specific CSV rendering, manifests, hashes, verification functions, and the
    M0-specific finalize error context remain local. The same path-safe ID predicate now validates
    Archive generation IDs. Durable pretty JSON encoding also has one byte-level implementation,
    preserving the trailing-newline wire contract used by frozen artifacts. Nine transaction tests,
    existing M0 idempotency/conflict suites, Archive tests, and an architecture gate cover the
    shared behavior. The batch removes five net production lines; added invariant tests account for
    the six-line increase in raw Rust source.
72. Added a research-owned dense Gaussian-elimination kernel and migrated the mathematically
    identical solvers used by M2 logistic training, M4 single-head training, and M4 dual-head
    training. The policy explicitly preserves each caller's empty/singular/non-finite errors and
    M4's finite-pivot requirement; pivot selection, row operations, thresholds, and floating-point
    order remain unchanged. Fixed synthetic datasets now assert the exact coefficient vectors for
    all three callers, and an architecture gate prevents private solver copies from returning. The
    fixed-size M4 caller converts only at the solver boundary and retains its serialized array
    schema. Other 3-by-3 calibration solvers remain separate because they use different elimination
    order. The batch removes 25 net production lines.
73. Physically moved the complete Crowd Entry runtime family and the dynamic configuration owner
    into `trading-runtime`. The root package now keeps only one-line compatibility exports for both
    public surfaces, reducing root-owned production source from 51,862 to 36,374 lines while
    preserving existing Rust imports, YAML fields, defaults, artifact paths, CLI text, settlement
    clocks, and fixed-seed Monte Carlo arithmetic. `AlphaRuleId` moved to `trading-core` because the
    runtime-owned configuration maps labels to this model-neutral domain identity; Alpha rules and
    decisions remain root-owned until the App migration. The runtime crate still depends only on
    core and infra, never research. The explicit crate boundary adds 36 total production lines, so
    this batch is recorded as ownership reduction rather than falsely claimed as net source
    reduction. Architecture gates, 251 runtime unit tests, every Crowd Entry integration suite, and
    the full workspace all-target regression pass.
74. Physically moved App plus its causally complete realtime decision family into
    `trading-runtime`: Alpha evaluation and registry, feature construction, market-structure and
    state classification, runtime aggregate types, alerts, strategy-to-liquidity linking, replay,
    and risk-report formatting. Root compatibility is now limited to one-line exports for those
    public paths. The pure shadow queue order state moved to `trading-core`; exchange, storage,
    SLO, Settlement, and Liquidity wire contracts continue to resolve from their existing core or
    infra owners. Root-owned production source fell from 36,374 to 9,824 lines, while runtime owns
    48,340 lines and still depends only on core and infra, never research. This ownership boundary
    adds 51 production lines for explicit compatibility and policy adapters, so it is not claimed
    as net source reduction. All 619 runtime tests, 121 architecture gates, fixed-seed Monte Carlo
    suites, startup-script tests, and the complete workspace all-target regression pass; no model,
    configuration, CLI, CSV/JSON, SQLite, or artifact protocol changed.
75. Isolated the production `trading_system` command parser from the one-release research
    compatibility parser. The default binary now compiles a 141-line runtime/operations-only CLI
    instead of the 1,004-line full command tree, while old research commands and top-level help are
    forwarded to `trading_research` with the original program name, arguments, standard streams,
    and exit status. The research dispatcher no longer imports runtime or operations
    implementations; architecture gates enforce both directions. This explicit compatibility
    boundary adds 122 net production lines and is therefore a runtime dependency-surface reduction,
    not a net source reduction. Formatting, all-target workspace checks, 122 architecture tests,
    three forwarding/help tests, and the complete workspace all-target regression pass. No runtime
    behavior, model arithmetic, schema, artifact path, or terminal analysis text changed.
76. Moved the model-neutral `StrategyOutcome`, `StrategyRiskMetrics`, and deterministic risk
    calculation into `trading-core`. Runtime keeps its paper-loss classifier and report-compatible
    public re-export, so App behavior and existing Rust paths remain unchanged; the new owner has
    no file, network, terminal, infra, runtime, or research dependency. This prerequisite adds
    three net production lines but removes the dependency obstacle for moving Governance, Ops, and
    Daily reporting into `trading-research` without creating a Runtime-to-Research edge. Exact
    drawdown, losing-streak, expectancy, profit-factor, and empty-sample behavior pass the existing
    20-test governance/risk suite, 123 architecture gates, and complete workspace regression.
77. Moved model-neutral Alpha governance state, thresholds, decisions, and assessment rules into
    `trading-core`, and physically moved Ops and Daily reporting into `trading-research`. The root
    library no longer compiles or exports Governance, Ops, or Daily report owners. Dynamic
    `AlphaConfig` labels and stages remain runtime-configurable and are translated only at the
    research CLI boundary; no field, default, threshold, or report text was frozen or changed.
    Settlement health continues to come from infra, and SLO files continue to use the shared infra
    reader. The batch removes 15 net production lines and prevents Runtime-to-Research dependency
    growth. The 20 governance/risk/report tests, 124 architecture gates, CLI forwarding tests, and
    complete workspace all-target regression pass.
78. Split the mixed Risk Report owner by execution responsibility. Runtime now retains only the
    41-line paper-loss classifier called while producing live paper records; the 374-line CSV
    loader, strategy-risk formatter, R2S diagnostic, artifact path, and report writer now live in
    `trading-research` and consume the Core risk calculation directly. The root library no longer
    compiles or exports Risk Report, while the research CLI keeps identical command output and
    artifact behavior. This removes two net production lines but, more importantly, removes about
    374 report-oriented lines from the realtime dependency surface. The 20 risk/governance tests,
    125 architecture gates, and complete workspace all-target regression pass.
79. Added a Core-owned backtest result protocol and moved the model-neutral grade, kline setup,
    wave pattern, structure setup, and price-zone facts it serializes into Core. The live Backtest
    producer re-exports the exact same Rust types and continues to invoke the realtime feature,
    state, and Alpha engines, preventing research/live formula drift. Optimization and Ruleset,
    together about 875 lines, were physically moved into `trading-research` and now consume only
    the Core protocol; the root library no longer compiles or exports them. Explicit protocol and
    compatibility imports add 19 net production lines, so this is recorded as a dependency and
    ownership reduction rather than net source reduction. Nine backtest tests, four optimization
    tests, the Ruleset suite, 126 architecture gates, CLI forwarding tests, and the complete
    workspace all-target regression pass without output, payout, threshold, or rule changes.
80. Physically moved the model-neutral feature facts into `trading-core`: data health, market
    state/regime, staircase, wave, kline, supertrend, dynamic-structure, pullback, microstructure,
    `FeatureSnapshot`, `LiveWindowState`, and timestamped values. The Runtime `types` owner fell
    from roughly 500 lines to 61 lines and now contains only the Alpha/market-structure-composed
    `MarketDecision` and operational `LiquidityReadinessDiagnostics`, while re-exporting the Core
    facts for source compatibility. Existing serde field names/defaults and fact construction order
    are unchanged. The explicit boundary adds three net production lines but removes about 476
    model-neutral lines from Runtime ownership. All 619 Runtime tests, 59 Alpha tests, nine Backtest
    tests, 127 architecture gates, and the complete workspace all-target regression pass.
81. Physically moved the deterministic indicator, wave, staircase, trend, dynamic-structure, and
    regime calculations into `trading-core`. Runtime keeps six one-line compatibility facades, while
    the configuration-dependent feature engine and kline structure remain Runtime-owned so every
    tunable field stays dynamic. The formulas and their original inline tests moved together without
    reordering floating-point operations; approximately 1,450 calculation lines leave the realtime
    ownership surface. Explicit Core module wiring, compatibility facades, and the architecture gate
    add 15 net production lines, so this is recorded as a dependency-surface reduction rather than
    total source reduction. Core tests, 59 Alpha tests, nine Backtest tests, 128 architecture gates,
    `cargo check --workspace --all-targets`, and the complete workspace all-target regression pass.
82. Removed the remaining private Lead5m AUC implementations and its private compatibility RNG and
    percentile interval. `trading-core` now owns the optional unweighted AUC semantics used by both
    Lead5m training and Future OOS, including the required `None` result for a single-class sample;
    the shared bootstrap owner preserves the exact zero-seed fallback and legacy 2.5%/97.5% index
    rules. This removes 18 net production lines without changing fixed-seed intervals, report
    fields, blockers, or model outputs. Seven Lead5m tests, 15 Lead5m Future OOS tests, 129
    architecture gates, `cargo check --workspace --all-targets`, and the complete workspace
    all-target regression pass with local loopback enabled for the REST fixtures.
83. Removed the research CLI dispatcher's dependency on Root compatibility facades for Core facts,
    Infra storage/SLO, Runtime configuration/model loading, and Research algorithms. CLI parsing now
    imports the Core-owned Backtest protocol directly; all research modules use their physical crate
    owners. The only remaining `trading_system` dependency is the live-formula Backtest producer,
    making that producer the explicit final blocker before physically moving the research command
    tree. Import consolidation removes four net production lines. Three forwarding-equivalence
    tests, 57 runtime-binary tests, four research-binary tests, 130 architecture gates,
    `cargo check --workspace --all-targets`, and the complete workspace all-target regression pass.
84. Isolated the Root-owned Backtest producer behind a dedicated 88-line command adapter. Backtest,
    Optimize, and Ruleset retain the same live feature/state engine and CLI behavior, while Risk,
    Governance, SLO, Replay, Ops, and Daily reporting remain in their research/governance owner.
    The general research dispatcher now has no `trading_system` dependency, removing the final
    dependency cycle that prevented its physical move into `trading-research`. The explicit module
    boundary adds seven net production lines and is not counted as source reduction. Fifty-seven
    runtime-binary tests, four research-binary tests, three forwarding-equivalence tests, 130
    architecture gates, and the complete workspace all-target regression pass.
85. Physically moved the 1,004-line full research/compatibility CLI definition from Root into
    `trading-research`. The research binary imports the new physical owner directly, while Root unit
    tests use a single compatibility re-export instead of retaining a second parser definition.
    Runtime production continues to compile only its 141-line service CLI. Command names, defaults,
    aliases, help text, argument conflicts, stdout/stderr, and forwarding exit codes are unchanged.
    Total production source is unchanged because this is a physical ownership move, but Root-owned
    production falls by approximately 1,002 lines to 7,384. Fifty-seven runtime-binary tests, four
    research-binary tests, three forwarding-equivalence tests, 131 architecture gates,
    `cargo check --workspace --all-targets`, and the complete workspace all-target regression pass.
86. Physically moved the configuration-free research command implementations for Crowd Entry joint
    path, M2/M3, M4, and Path Risk into `trading-research`. Root now routes these commands through
    the Research-owned dispatcher and no longer owns their approximately 2,050 implementation
    lines; configuration-dependent M0, Microstructure, report, governance, and live-formula
    Backtest adapters intentionally remain at the boundary so Research still has no Runtime or Root
    dependency. New architecture gates enforce the physical owner and shared Infra persistence.
    Explicit dispatcher imports add 19 net production lines, so this is an ownership/dependency
    reduction rather than a source-reduction claim. Root-owned production falls from 7,384 to
    5,348 lines; Research owns 42,190. Formatting, all-target workspace checks, 131 architecture
    gates, and the complete workspace all-target regression pass without changing model arithmetic,
    dynamic configuration, CLI text, or CSV/JSON/SQLite/artifact protocols.
87. Split three report commands at the dynamic-configuration boundary. Root now resolves YAML
    paths, protocol hashes, feature versions, bootstrap settings, and research storage budgets,
    then passes explicit requests to Research-owned Cross-market Probability, ten-minute pricing,
    and Poly Two-leg report executors. Formatting, parsing, metrics, compressed persistence, and
    terminal output are now owned by trading-research; Fusion and Candidate governance remain in
    the Root adapter because they still load Runtime-owned frozen models or translate dynamic
    policy. The typed boundary adds 60 net production lines and reduces Root ownership by 44 lines,
    so this is deliberately recorded as dependency separation rather than source reduction.
    Formatting, all-target checks, 131 architecture gates, and the complete workspace all-target
    regression pass with no configuration, report text, metric, or artifact protocol change.
88. Moved the configuration-free Lead5m dataset builder and complete Future OOS command lifecycle
    into `trading-research`. Dataset admission, rejection reporting, OOS initialization, update,
    status/watch output, and default freeze-time behavior now execute from the Research owner;
    Root retains M0 training and canonical dataset construction because those still translate
    dynamic Runtime configuration. Architecture gates prevent these Lead5m paths from returning to
    the Root adapter. The explicit request owner adds 29 net production lines while reducing Root
    ownership by 61 lines, so this is an ownership/dependency reduction rather than net reduction.
    Formatting, all-target checks, 131 architecture gates, and the complete workspace all-target
    regression pass without CLI, model, dataset, OOS state, or terminal-output changes.
89. Moved canonical M0 dataset execution into `trading-research`: SQLite snapshot admission,
    SQLite/CSV reconciliation, compact-depth versus legacy microstructure source selection, causal
    aggregation, feature-eligibility audit, artifact persistence, and status output. Root now only
    resolves dynamic paths, futures pair, protocol identity, and timing thresholds into a typed
    request. No configuration value was frozen, and explicit compact-depth path validation remains
    unchanged. The request boundary adds 35 net production lines while reducing Root ownership by
    88 lines. Formatting, all-target checks, 131 architecture gates, and the complete workspace
    all-target regression pass without dataset schema, rejection policy, output, or path changes.
90. Moved M0 training, candidate selection, sealed-OOS evaluation, validation-state construction,
    artifact collision checks, freeze locking, atomic model publication, and optional Lead5m joint
    training into `trading-research`. Root now validates the research-only policy and translates
    dynamic Runtime configuration into an explicit request containing protocol hashes, feature and
    timing policy, validation requirements, and artifact paths. The M0 Root adapter falls by 298
    production lines; the typed Research owner adds 342, for 44 net production lines. This is an
    ownership and dependency boundary, not a source-reduction claim. Formatting, all-target checks,
    131 architecture gates, and the complete workspace all-target regression pass without changing
    candidate arithmetic, validation gates, model files, lock behavior, or terminal output.
91. Physically moved the 970-line Backtest producer into `trading-runtime`, where the realtime
    feature engine, market classifier, Alpha rules, exchange client, and domain facts already live.
    Root now retains a one-line compatibility export for existing Rust callers, while the research
    CLI adapter calls the Runtime owner directly. This preserves the deliberate use of live formulas
    without making `trading-research` depend on Runtime or maintaining a second research formula.
    Root ownership falls by 970 production lines to 3,887; explicit module/facade documentation adds
    four net production lines. Nine Backtest tests, 131 architecture gates, formatting, all-target
    checks, and the complete workspace all-target regression pass without cache, fetch, feature,
    grading, settlement-horizon, report, or CLI changes.
92. Moved As-of Reversal and Alpha Context report execution into `trading-research`: historical
    and exact-window loading, provenance validation, horizon parsing, quality filtering, metric
    construction, formatting, empty-output policy, and atomic JSON persistence. Root now resolves
    dynamic input/output templates and maximum markout lag, then builds typed requests. The Freeze
    command remains Root-owned because it applies the Runtime-configured governance policy. Typed
    requests add 86 net production lines while reducing Root ownership by 88 lines. Sixty-one
    Microstructure tests, 131 architecture gates, formatting, all-target checks, and the complete
    workspace all-target regression pass without report, window, error-text, or artifact changes.
93. Moved the remaining Microstructure Edge report executor into `trading-research`, including
    historical filtering, action selection, chronological OOS, random forward windows, fixed-window
    aggregation, formatting, and atomic text persistence. Root now supplies only dynamic input and
    output paths plus the configured markout-lag limit. The typed request adds 41 net production
    lines while reducing Root ownership by 115 lines. Formatting, all-target checks, 131 architecture
    gates, the Microstructure suites, and the complete workspace all-target regression pass without
    changing schedule validation, sample filtering, JSON payloads, report text, or output paths.
94. Moved the complete Microstructure Freeze lifecycle into `trading-research`. The dynamic policy
    remains a Core-owned configuration value and is cloned from Runtime configuration into the
    request; Research now owns enablement and Paper/Live guards, finalization checks, complete-window
    loading, metric construction, state locking, idempotent update, state persistence, report
    persistence, and status output. Root only resolves configured paths and timing inputs. The typed
    boundary adds 32 net production lines while reducing Root ownership by 55 lines. Twenty-one
    Freeze tests, 131 architecture gates, formatting, all-target checks, and the complete workspace
    all-target regression pass without governance, state schema, report, or output changes.
95. Moved archive orchestration and inventory discovery into `trading-runtime`, while retaining
    low-level bundle, manifest, safety, and transaction primitives in `trading-infra`. Runtime now
    owns dynamic configuration expansion, shutdown handling, archive source inventory, and command
    execution; Root retains a one-line compatibility export. Architecture gates enforce this split
    and prevent the orchestration from returning to Root. Root ownership falls by 688 production
    lines to 2,941; Runtime owns 47,703 lines. Module documentation and the compatibility boundary
    add six net production lines, so this is an ownership reduction rather than a source-reduction
    claim. Six archive integration tests, 131 architecture gates, formatting, all-target checks,
    and the complete workspace all-target regression pass without changing archive manifests,
    checksums, source selection, safety policy, terminal output, or dynamic configuration.
96. Moved the remaining Liquidity service assembly into `trading-runtime`: dynamic level,
    monitoring, wall-state, tape-recorder, engine-state, snapshot, driver, bootstrap, health,
    HTTP-handle, terminal-watch, and CLI lifecycle adapters now live beside the Runtime-owned
    engine. The realtime CLI calls that owner directly, while Root exposes thin compatibility
    modules for existing Rust paths. All configuration fields remain dynamically translated; no
    policy value was frozen or removed. Root ownership falls by 610 production lines to 2,331.
    The explicit Runtime namespace and stronger architecture assertions add 21 net production
    lines, so this is an ownership/dependency reduction rather than a source-reduction claim.
    Twenty-six Liquidity tests, 132 architecture gates, formatting, all-target checks, dependency
    inspection, and the complete workspace all-target regression pass. Runtime depends only on
    Core and Infra, with no Root or Research reverse dependency; HTTP schema, CLI text, latency
    filtering, shutdown behavior, snapshot arithmetic, and dynamic configuration remain unchanged.
97. Removed the second direction source from all fifteen Alpha rule implementations. Rule direction
    is now derived by the object-safe `AlphaRule` default method from the canonical metadata table,
    which already controls each rule's label, default policy, and baseline expectancy. Match
    predicates, per-rule configuration, candidate scoring, and public rule IDs are unchanged. A
    registry-wide test proves every constructed rule resolves to its canonical metadata direction.
    This is a real reduction of 63 production lines (115,433 to 115,370), not an ownership move.
    Twenty-seven Alpha tests, formatting, all-target checks, and the complete workspace all-target
    regression pass without changing fixed inputs, signal direction, rule order, or output schema.
98. Replaced the model-local CSV deduplication scanners in M2 feature-ledger and Path Risk
    prediction/settlement persistence with Infra's shared composite-key delivery index. The shared
    implementation reads active files plus rotated and compressed archives, so an OOS restart after
    rotation cannot re-emit an already archived event. M2 continues to key by
    `event_cluster_id + phase`; Path Risk continues to key by `window_id + phase`. Rendering,
    sorting, headers, numeric precision, append durability, and all CSV paths remain unchanged.
    Architecture gates prohibit the three deleted local scanners from returning. This is a real
    reduction of 52 production lines (115,370 to 115,318). Six M2 Future OOS tests, seven Path Risk
    focused tests, 132 architecture gates, formatting, all-target checks, and the complete workspace
    all-target regression pass without changing model arithmetic, JSON state, or CSV schemas.

99. Removed obsolete App liquidity-gating prototypes that were compiled only for tests but had no
    remaining caller or assertion, and moved the two predicates still exercised by the Liquidity
    readiness suite into the adjacent test helper module. The active readiness policy remains the
    single production implementation and all thresholds continue to come from dynamic
    configuration. An architecture gate prevents the retired prototypes and duplicate predicates
    from returning to production owners. This is a real reduction of 282 production lines
    (115,318 to 115,036), without deleting any test case or assertion. Nineteen focused Liquidity
    readiness tests, formatting, workspace all-target checks, architecture gates, and the complete
    workspace regression pass without changing runtime behavior, schemas, or terminal output.

100. Isolated the legacy scan-decision formatter and its private rendering helpers inside the
    adjacent Display test module. Golden terminal-text tests retain the complete legacy formatter,
    while the production Display owner no longer carries that compatibility implementation. No
    current formatter, CLI route, schema, threshold, or model behavior changed. This removes a
    further 136 production lines from the measured surface (115,036 to 114,900); 30 Display tests,
    19 Liquidity readiness tests, formatting, workspace all-target checks, and architecture gates
    pass.

101. Unified the byte-for-byte compatible ridge-Platt fitting arithmetic used by Runtime Crowd
    Entry calibration and Research joint-path calibration in the Core probability kernel. The
    shared implementation preserves the historical probability clipping, initialization, ridge,
    Newton iteration count, update order, convergence threshold, coefficient bounds, and consumer
    error text. Runtime and Research retain their model-specific sample admission and publication
    gates. This removes 13 production lines overall (114,900 to 114,887) while deleting both local
    Newton solvers; golden coefficient/probability tests and an architecture gate prevent arithmetic
    drift or solver duplication from returning.

102. Centralized artifact-adjacent expiring lock-path derivation in Infra and migrated
    Microstructure Freeze plus Cross-market Fusion to that owner. Both callers preserve their
    historical `.json.lock` names, stale durations, conflict text, stale-lock recovery, and public
    lock aliases; parent-directory creation and owner-safe cleanup remain Infra responsibilities.
    This removes another 13 production lines (114,887 to 114,874), and architecture gates prohibit
    local lock-path reconstruction from returning.

103. Retired the complete Root `src/research/*` Rust compatibility façade after repository-wide
    reference checks proved that no supported CLI, configuration, test, runtime path, or artifact
    reader still used `trading_system::research`. All implementations remain in `trading-research`
    or Core, and the one-release `trading_system` process-level command forwarding remains intact.
    The retirement removes 51 production lines and 25 source files (114,874 to 114,823); the
    optional Research binary still builds with `research-cli`, while the default Runtime build
    remains free of a Research dependency. The retirement inventory records the original commit,
    replacement owners, and recovery path.

104. Moved the complete Ten-minute Candidate Update executor from the Root Research binary adapter
    into `trading-research`: typed markout admission, protocol binding, window construction, path
    collision protection, state locking, state/model/report persistence, candidate summaries, and
    terminal status rendering now live with the candidate model lifecycle. Root only translates
    dynamic Runtime configuration and resolves optional CLI paths/templates into a typed request.
    Root ownership falls by 135 lines to 2,145; the explicit request boundary adds 38 net production
    lines overall (114,823 to 114,861), so this is an ownership/dependency correction rather than a
    total-line reduction claim. No configuration value, protocol hash, JSON field, path, terminal
    line, Paper/Live guard, or training behavior changes.

105. Moved the complete Cross-market Fusion update lifecycle from the Root adapter into
    `trading-research`: typed phase/window admission, calibration/future partitioning, historical
    projection replay, validation evidence, suite readiness/training, frozen artifact publication,
    governance state/report persistence, and terminal rendering now share the Research owner. The
    frozen Markov artifact is read through Infra storage directly instead of routing a research
    operation through Runtime. Root now only resolves dynamic configuration and CLI paths into a
    typed request, removing 370 net production lines from the Root owner. The new explicit Research
    boundary and retained owner-side regression helper add 50 net production lines overall
    (114,861 to 114,911), so this batch corrects ownership and dependency direction rather than
    claiming total-line reduction. Model arithmetic, thresholds, version strings, JSON/state
    schemas, artifact paths, terminal text, and Paper/Live guards remain unchanged.

106. Centralized canonical OOS identity serialization in Core and migrated M2, M3-v3, M4, and
    Path Risk identities to it. Each model still clears only its historical self-referential
    `identity_sha256` field and preserves its existing prefixed or unprefixed SHA-256 encoding, so
    all frozen identity values and loaders remain byte-compatible. The explicit generic kernel and
    its golden compatibility test add 16 net production lines (114,911 to 114,927); this is a
    lifecycle consistency gate rather than a line-reduction claim. An architecture test prevents
    model-local clone/normalize/serialize implementations from returning.

107. Centralized ordered recent-series normalization in Core and migrated Binance REST pagination,
    Backtest candle/OI caches, and Runtime startup seeding. All consumers preserve stable ascending
    ordering, first-row retention for duplicate timestamps, zero-limit behavior, and the exact most
    recent-N truncation. This removes 12 net production lines (114,927 to 114,915), deletes three
    private normalization implementations, and adds an architecture gate preventing them from
    returning. Cache file formats, REST limits, warmup filtering, and runtime behavior are unchanged.

108. Moved the Backtest candle/OI cache, cache-key sanitation, and cache options from Runtime into
    `trading-infra`, while Runtime retains a compatibility re-export for existing callers. Infra now
    owns the model-neutral JSON persistence and uses the shared recent-series normalization for both
    data types. This removes 150 production lines from the realtime Backtest owner and advances the
    remaining Backtest command toward Research ownership; the generic typed persistence boundary
    adds 20 net production lines overall (114,915 to 114,935), so this is a runtime dependency-surface
    reduction rather than a total-line reduction claim. Cache paths, JSON bytes, error context,
    refresh behavior, and public Rust names remain unchanged.

109. Moved recent Backtest market-data acquisition into `trading-infra`: request-plan sizing,
     paginated Binance futures/spot retrieval, candle-cache fallback, open-interest cache policy,
     and the Chinese OI degradation notes now have one model-neutral I/O owner. Runtime only
     normalizes the dynamic horizon list, maps the live Config into a typed request, and executes
     the existing feature/formula chain. The compatibility re-exports for `BacktestFetchPlan` and
     OI policy helpers remain in Runtime, so existing callers and tests keep their public names.
     This removes 189 production lines from the Runtime Backtest owner, but the explicit request and
     returned-data boundary adds 71 net production lines overall (114,935 to 115,006); it is an
     architecture/dependency correction rather than a total-line reduction claim. REST limits,
     cache keys and bytes, refresh semantics, OI fallback wording, dynamic config values, and
     Backtest reports remain unchanged. The new architecture gate and complete workspace regression
     pass prevent acquisition logic from returning to Runtime.

110. Centralized generic `SettlementTaskDraft` construction in Core and migrated the seven
     production settlement adapters (Alpha Context, Cross-market, Microstructure, Paper,
     Poly Two-leg, Ten-minute Pricing, and Crowd Entry). The constructor owns the shared
     `SettlementId` derivation and common lane/trace/protocol/payload/target metadata while each
     adapter retains its model-specific payload, lag policy, extrema tracking, and dynamic fields.
     The resulting task IDs, JSON payloads, validation behavior, and Kernel wire shape are covered
     by a Core golden test and an architecture gate. This batch adds 20 net production lines
     (115,006 to 115,026), so it is an ownership/duplication correction rather than a line-reduction
     claim; no model, settlement, CSV, JSON, or SQLite schema changes are intended.

111. Centralized Settlement evidence identity/target validation in Core and migrated the six
     production App adapters. Each adapter still computes its own expected settlement ID and,
     where applicable, target timestamp; Core now applies the same fail-closed comparison and
     preserves the adapter-specific error prefix. The two adapters without a target check pass
     `None`, so their historical validation semantics remain unchanged. A Core behavior test and
     architecture gate cover the shared owner and callers. This batch adds 4 net production lines
     (115,006 to 115,010), so it is a small ownership/lifecycle correction rather than a
     line-reduction claim; settlement IDs, target handling, result fields, and schemas are unchanged.

112. Retired the unused Crowd Entry legacy settlement resolver from the production surface. A
     repository-wide reference audit found no runtime, CLI, configuration, artifact reader, or
     supported integration caller; the only callers were the existing settlement unit fixtures.
     The legacy payload/result types, resolver functions, and exports now compile only inside the
     test module, preserving all 22 legacy behavior assertions without keeping a second executable
     settlement path. The architecture gate records this ownership boundary. This removes 165
     production lines (115,010 to 114,845); active Monte Carlo, Joint Path, Dual Shadow, CSV, JSON,
     and SQLite protocols are unchanged.

113. Unified the durable and buffered JSON pair persistence paths in the shared OOS lifecycle. The
     public `persist_json_pair` and `persist_json_pair_buffered` APIs remain unchanged, but both
     now use one policy-aware implementation, removing the duplicated artifact lookup and error
     wrapping. An architecture gate prevents the buffered helper from returning. JSON bytes,
     newline behavior, write order, durability policy, and all OOS state/report schemas remain
     unchanged. This removes 9 production lines (114,845 to 114,836).

114. Retired the Crowd Entry V5/V6 Dual Shadow comparison execution chain while retaining both
     models as independent predictors and Settlement Kernel lanes. The paired opportunity state
     machine, first-ready/comparison writer, runtime state writer, settlement adapter, four stale
     configuration fields, and execution-only tests are gone. Historical state, evaluation,
     freeze, comparison, settlement payload/result, CSV, JSON, SQLite, and artifact readability
     remain owned by a read-only archive module. Across the complete retirement batch the measured
     production surface falls from 110,085 to 108,460 lines; relative to the 120,894-line baseline,
     the cumulative reduction is 12,434 lines and all oversized production files remain eliminated.

Every code batch above passed `cargo test --workspace --all-targets` before its commit. This is an
intermediate progress record, not a release approval; the two-hour dry-run and final size/dependency
gates remain outstanding.

## Release verification checkpoint

- `cargo fmt --all --check`: passed.
- `cargo check --workspace --quiet`: passed without warnings after collector isolation.
- `cargo test --workspace --all-targets --quiet`: passed; the main crate reported 832 unit tests
  passing, and all integration/script groups passed.
- `cargo build --workspace --release`: passed.
- Release binaries are both approximately 27 MiB. Current hashes are:
  - `trading_system`: `9fd30fcd42a7362c4f83b71613b9c97e61bbac9c4ea46d81faaeeb92e292c4c4`
  - `trading_research`: `b4fd34d1915a450d36d15338826468be908a731c5cdcadb2425355a1bca1de02`
- Runtime/research CLI help, architecture boundaries, research forwarding and 76 startup-script
  tests passed. No service or data process was started by this checkpoint.
- `cargo tree` confirms `trading-runtime` has no `trading-research` dependency, and `trading-core`
  has no infra/runtime/research dependency.
