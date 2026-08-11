# Ten-Minute M0 Probability Operations

## Scope And Safety

This is a Research/Shadow-only fixed wall-clock ten-minute probability model.
It predicts the contract outcome from the first M0 observation. It does not
enable Paper, Live, automatic strategy registration, or order execution.

The monitor is read-only. It reads the runtime JSON written by the existing
main research pipeline and does not start market streams or services.

## Build Once

From the repository root:

```bash
cargo build --release
```

The launcher deliberately refuses to build automatically. A missing release
binary is an operator-visible error.

## Runtime Order

1. Start the existing main research pipeline using the normal supervised
   research procedure.
2. Build an immutable canonical M0 dataset from the settlement database and
   reconcile it against settled v4 markouts.
3. Train a frozen M0 candidate manually from that verified dataset.
4. Keep the main pipeline running so new M0 predictions can be written.
5. Open the read-only M0 monitor in a separate terminal.

Training:

```bash
target/release/trading_system ten-minute-m0-train \
  --config /Users/dongqing/trading_system/config.yaml \
  --dataset-dir /Users/dongqing/trading_system/artifacts/research_runs/<dataset-id>
```

Optional Lead5m challenger training uses the same canonical core dataset and a
separately verified Lead5m enrichment dataset. It never replaces the exact
ten-minute Poly model:

```bash
target/release/trading_system ten-minute-m0-train \
  --config /Users/dongqing/trading_system/config.yaml \
  --dataset-dir /Users/dongqing/trading_system/artifacts/research_runs/<core-dataset-id> \
  --lead5m-dataset-dir /Users/dongqing/trading_system/artifacts/ten_minute_m0/lead5m/<lead5m-dataset-id> \
  --lead5m-model /private/tmp/lead5m-dryrun/model.json \
  --lead5m-audit /private/tmp/lead5m-dryrun/audit.json
```

The command prints the canonical dataset hashes, paired train/selection/
historical-holdout counts, Brier and Log Loss for every benchmark, calibration
evidence, and every rejection blocker. A rejected run writes the audit but
does not create or replace the Lead5m model. A passing artifact is still
`研究模型，未接入 Paper/Live`.

Monitor:

```bash
bash /Users/dongqing/trading_system/scripts/start_ten_minute_m0_probability.sh \
  /Users/dongqing/trading_system/config.yaml
```

One-shot read-only check:

```bash
target/release/trading_system ten-minute-m0-probability \
  --config /Users/dongqing/trading_system/config.yaml \
  --once
```

`等待主管道数据源` means the runtime snapshot has not been produced. The
monitor waits or exits in `--once` mode; it does not create another collector.

## Probability States

- `研究概率`: a structurally valid frozen candidate may be displayed, but it
  has not passed the genuinely future OOS gates and is not an instruction.
- `历史时间留出`: the final chronological 20% of a historical rebuild. It is
  excluded from fitting and selection, but is not described as untouched OOS
  because historical labels have already been examined during prior research.
  It never counts toward the post-freeze event requirement.
- `OOS验证中`: future events are accumulating after the artifact freeze.
- `已通过未来 OOS`: all event-count, 48-hour, session, volatility, Brier,
  Log Loss, ECE, calibration, high-confidence, slice, and bootstrap gates have
  passed. This label still does not enable Paper or Live.

Internal and Poly are separate models. Poly is shown only when the quote is
fresh and belongs to the exact same ten-minute contract. A 15-minute or shifted
contract is not a usable substitute.

## Safe Dry Run

To audit without replacing configured artifacts, use explicit temporary output
paths:

```bash
DRY_RUN_DIR="$(mktemp -d /private/tmp/ten-minute-m0-dryrun.XXXXXX)"
target/release/trading_system ten-minute-m0-train \
  --config /Users/dongqing/trading_system/config.yaml \
  --dataset-dir /Users/dongqing/trading_system/artifacts/research_runs/<dataset-id> \
  --internal-model "$DRY_RUN_DIR/internal.json" \
  --poly-model "$DRY_RUN_DIR/poly.json" \
  --validation-state "$DRY_RUN_DIR/validation.json"
```

Never point a verification run at the configured production research artifact
paths unless replacement is intentional.

## 2026-08-11 Existing-Data Evidence

Read-only source:

- file: `logs/ten_minute_pricing_markouts_v4.csv`;
- CSV data rows: 4,730;
- admitted independent M0 events: 1,161;
- rejected later phases: 3,481;
- chronological Internal split: 696 train / 232 calibration / 233 historical
  chronological holdout;
- Internal frozen feature groups: 39;
- encoded coefficient width: 195.

The real Internal candidate was correctly rejected:

- training Brier: 0.231517;
- calibration Brier before Platt: 0.258394;
- raw structural calibration Brier: 0.250710;
- training logit/outcome covariance: 0.060885;
- calibration logit/outcome covariance: -0.000758;
- fitted Platt slope: -0.018302.

The calibration ranking is effectively absent and slightly reversed. The
candidate therefore fails the positive-slope structural gate and no official
research artifact should be promoted from this run. This is evidence of
high-dimensional overfit or temporal instability, not evidence for a usable
probability edge.

Strictly aligned Poly eligibility was 0 train / 0 calibration / 0 sealed OOS.
The historical external quotes in this cohort were from a different horizon or
contract alignment, so no Poly Challenger can be trained from them.

These are model-quality findings, not software-test failures. Do not weaken the
clock alignment, positive calibration slope, or OOS gates to make the run pass.

## 2026-08-11 Repaired Candidate-Selection Evidence

After replacing single-window Platt fitting with expanding OOF calibration and
adding the deterministic candidate ladder, a new read-only snapshot was
trained from the same append-only source.

- snapshot path: `/private/tmp/ten-minute-m0-repair.IOibaX/source.csv`;
- snapshot SHA-256:
  `d9c14e1174367cd294c231a202c6d56ed745bc154af1ccedd2021bc8022b2f86`;
- CSV data rows: 4,782;
- admitted independent M0 events: 1,174;
- chronological split: 704 train / 234 selection / 236 historical
  chronological holdout;
- expanding OOF events per candidate: 604;
- Poly remained ineligible because exact ten-minute contract alignment was
  unavailable.

No Internal candidate won the chronological selection cohort:

| Candidate | Width | Platt slope | Brier | Constant | Raw structural | Log Loss | Constant | Raw structural |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| core_linear | 23 | 0.153521 | 0.251120 | 0.250000 | 0.250416 | 0.695390 | 0.693147 | 0.694059 |
| all_linear | 89 | 0.002916 | 0.250726 | 0.250000 | 0.250416 | 0.694599 | 0.693147 | 0.694059 |
| full_gam | 195 | 0.001450 | 0.250731 | 0.250000 | 0.250416 | 0.694610 | 0.693147 | 0.694059 |

All three candidates lost to both the constant and raw structural benchmarks
on Brier and Log Loss. The near-zero `all_linear` and `full_gam` slopes confirm
that additional complexity did not contain stable chronological ranking
information. `core_linear` retained more ranking signal but still made
probability quality worse.

The dry run therefore returned `无胜出模型`, produced no model or validation
artifact, and left configured research, Paper, and Live paths unchanged. This
is the required fail-closed result. More rows alone do not establish an edge;
future training must continue to beat both benchmarks before an artifact is
eligible to freeze.

## 2026-08-11 Canonical Dataset And Retraining Evidence

The settlement database was read through a fixed high-water snapshot,
reconciled against the v4 markout CSV, and published as an immutable dataset:

- dataset:
  `/Users/dongqing/trading_system/artifacts/research_runs/ten_minute_m0_dataset_20260811_v1`;
- cutoff: `1786432307218` ms;
- accepted independent M0 events: 1,181;
- rejected rows: 3,630 (`non_m0=3598`, `late_settlement=31`,
  `unsettled=1`);
- reconciliation: 1,181 matched, 0 pending, 0 CSV-only, 0 SQLite-only,
  0 conflicts;
- chronological split: 708 training / 236 selection / 237 historical
  chronological holdout;
- UP balance: training 354/708 (50.0%), selection 106/236 (44.9%),
  historical holdout 119/237 (50.2%).

Artifact SHA-256 values recorded by the manifest:

| File | SHA-256 |
| --- | --- |
| `core.csv` | `8a72385ef7a692a00dbdf5595e605bab811492240004ac2b73930b711d4bf461` |
| `audit.json` | `3d594945d1f4561575ab167a1c30d880471683d35f3226ff3962e79b264cccd1` |
| `joined.csv` | `2eebf01db983b8771e09019da35303fc3a812891cefbef01c48463267aeb1558` |
| `microstructure.csv` | `6d5fb73a8ec4647550dc19633ccb863db5071b818418920b3a1be6d1ba1e2963` |
| `rejected.csv` | `b2bb112a8f8e588f84ff40713826b7069d6c04fe5ee82e19ef568932823b3c4b` |

Feature eligibility was frozen using only the 708-row training period. Thirty
four numeric features passed. The following were blocked:

- `realized_volatility_60s_bps`, `mlofi_l5`, and
  `cancel_execute_imbalance`: completely missing;
- `absorption_score`: 62.3% coverage with overall, session, and daily
  coverage failures;
- `refill_score`: 56.5% coverage with overall, session, daily, and daily
  coverage-spread failures;
- `flow_state`, `cvd_trend`, and `depth_pressure`: the immutable v1 audit did
  not contain categorical-quality records, so the verified loader blocks them
  instead of assuming eligibility. New dataset builds audit categorical
  presence and level variation.

Only 149 events had causal pre-M0 microstructure matches, spanning 24.7 hours.
This is below the enhancement requirement of 1,000 events and 168 hours, so
the enhanced challenger was not trained or promoted.

The canonical dry run used the verified hashes and the eligible-feature
allowlist. No Internal candidate passed the middle selection cohort:

| Candidate | Width | OOF | Platt slope | Brier | Constant | Raw structural | Log Loss | Constant | Raw structural |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| core_linear | 21 | 608 | 0.103198 | 0.250603 | 0.250000 | 0.250152 | 0.694352 | 0.693147 | 0.693467 |
| all_linear | 69 | 608 | 0.003198 | 0.250613 | 0.250000 | 0.250152 | 0.694374 | 0.693147 | 0.693467 |
| full_gam | 169 | 608 | 0.001498 | 0.250617 | 0.250000 | 0.250152 | 0.694381 | 0.693147 | 0.693467 |

All candidates were worse than 0.25, the training-rate constant benchmark,
and raw structural probability on both Brier and Log Loss. The trainer
therefore returned `无胜出模型`, did not inspect the final historical holdout
for model selection, created no replacement artifact, and left configured
Research, Paper, and Live paths unchanged.

If a later canonical run produces a winner, its validation state records the
historical evaluation as `historical_chronological_holdout`. Genuine future
OOS begins only after the artifact freeze and remains the sole route to a
validated status.

## 2026-08-12 Lead5m Real-Data Dry Run

The Lead5m enrichment was rebuilt from the immutable canonical core dataset
and the existing two-leg markout report. Matching uses the exact ten-minute
window, exact target settlement time, outcome, protocol, and capture checks.
Source-specific event identifiers are not assumed to share a namespace, and
nearest-time matching is forbidden.

- Lead5m dataset:
  `/Users/dongqing/trading_system/artifacts/ten_minute_m0/lead5m/lead5m_real_20260812_v2`;
- admitted core events: 841 of 1,181;
- chronological cohorts: 535 training / 153 selection / 153 historical
  chronological holdout;
- rejected rows: 3,810 non-M0, 6 unresolved, 94 unknown core event, and 334
  outside the causal capture-delay limit;
- `lead5m.csv` SHA-256:
  `df386edc30ca891e0dcf0b7c5cb2310ca8fc3be3c13b23b7bdfb54318e6c88f8`.

The predeclared release minimum is 600/200/200, so model fitting was not
allowed. The run still wrote an auditable no-winner result with the available
selection benchmarks:

| Benchmark | Events | Brier | Log Loss | AUC | High-confidence wrong |
| --- | ---: | ---: | ---: | ---: | ---: |
| active quote | 153 | 0.260745 | 0.717535 | 0.496810 | 44.19% of 43 |
| 0.25 baseline | 153 | 0.250000 | 0.693147 | 0.500000 | n/a |
| raw structural | 153 | 0.251371 | 0.695929 | 0.467210 | n/a |
| training-rate constant | 153 | 0.251283 | 0.695713 | 0.500000 | n/a |

The blockers were `training_events<600`, `selection_events<200`,
`historical_holdout_events<200`, and `paired_internal_model_unavailable`.
No Lead5m candidate artifact was created. Although the historical holdout
active quote reached AUC 0.583933 and Brier 0.248971, that cohort cannot be
used to reverse the predeclared selection decision.

The same real-data run also verified the compact depth publisher. A strict
in-memory versus CSV comparison initially exposed a one-ULP JSON float
round-trip difference in fractional cancellation quantity. Enabling exact
float round trips fixed the false publication conflict. A controlled collector
run then finalized a 61-row hourly partition with continuous one-second order,
matching compressed and uncompressed hashes, and no temporary files. Crash or
restart recovery remains covered by the staging-resume regression test.

## Lead5m Strict Future-OOS Signal Validation

This validator asks one narrow question: whether the raw M0 active-leg quote
contains stable information about the exact fixed ten-minute outcome. It does
not fit a calibrated probability model, choose a direction, register a
strategy, or enable execution. Even `Lead5m排序信号通过` validates only this
signal channel. A later calibration protocol would require a newly frozen
training cohort and another strictly later OOS cohort.

Build the release binary once. The watcher refuses to build automatically:

```bash
cd /Users/dongqing/trading_system
cargo build --release
```

Before creating the real boundary, prove the workflow in a temporary output
directory. Set `FREEZE_AT_MS` immediately before `init`; initialization never
backfills the gap between the historical artifact cutoff and this clock:

```bash
DRY_RUN_DIR="$(mktemp -d /private/tmp/lead5m-oos-dryrun.XXXXXX)"
FREEZE_AT_MS="$(($(date +%s) * 1000))"

target/release/trading_system ten-minute-m0-lead5m-oos init \
  --reference-dataset-dir /Users/dongqing/trading_system/artifacts/ten_minute_m0/lead5m/lead5m_real_20260812_v2 \
  --poly-markouts /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv \
  --output-dir "$DRY_RUN_DIR" \
  --freeze-at-ms "$FREEZE_AT_MS" \
  --max-spread 0.10

target/release/trading_system ten-minute-m0-lead5m-oos update \
  --poly-markouts /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv \
  --output-dir "$DRY_RUN_DIR"

target/release/trading_system ten-minute-m0-lead5m-oos status \
  --output-dir "$DRY_RUN_DIR"
```

The temporary update must admit zero historical events. A nonzero event count
is valid only when a genuinely post-freeze M0 observation has also reached its
T+600 aggregate-trade settlement during the test. Inspect the frozen clock,
identity hash, rejection counters, and absence of any model JSON before
creating the real state.

Create the real state exactly once. Omit `--freeze-at-ms` so the command freezes
the current UTC millisecond internally:

```bash
target/release/trading_system ten-minute-m0-lead5m-oos init \
  --reference-dataset-dir /Users/dongqing/trading_system/artifacts/ten_minute_m0/lead5m/lead5m_real_20260812_v2 \
  --poly-markouts /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv \
  --output-dir /Users/dongqing/trading_system/logs/lead5m_future_oos_v1 \
  --max-spread 0.10
```

Never delete or reinitialize that directory to improve results. An identity
change requires a new versioned output directory. Start the thin watcher only
after inspecting the one-time initialization output:

```bash
bash /Users/dongqing/trading_system/scripts/start_lead5m_future_oos.sh \
  --poly-markouts /Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv \
  --output-dir /Users/dongqing/trading_system/logs/lead5m_future_oos_v1
```

Press Ctrl-C to stop. The watcher runs one update followed by one read-only
status operation, sleeps interruptibly, and forwards termination to its current
child. It reuses the existing markout stream and starts no market collector.

Artifacts inside the output directory:

- `lead5m_future_oos_events_v1.csv`: append-only admitted future events;
- `lead5m_future_oos_state_v1.json`: frozen identity, consumed IDs, and audit;
- `lead5m_future_oos_report_v1.json`: replaceable metrics and exact blockers;
- `lead5m_future_oos_state_v1.lock`: advisory single-writer lock file.

State meanings:

- `等待未来样本`: no eligible post-freeze settlement exists;
- `Lead5m信号验证中`: future samples or coverage are incomplete;
- `Lead5m排序信号通过`: every frozen ranking, score, calibration, slice, and
  block-bootstrap gate passed; no calibrated model exists;
- `Lead5m信号失效`: coverage completed and at least one quality gate failed.

## 2026-08-12 Lead5m Future-OOS Freeze Evidence

The first real initialization dry run exposed and fixed one operational
lineage bug. The validator originally required the current append-only Poly
CSV to have the same whole-file SHA-256 as the historical reference snapshot.
That made initialization impossible as soon as the collector appended a valid
new row. The corrected rule still requires the historical snapshot SHA-256 to
match an exact line-aligned prefix of the supplied stream. New suffix rows are
allowed; mutation of any frozen historical byte remains a hard failure.

The regression suite proves both sides of this contract: append-only growth
can initialize without backfilling the gap, while mutated reference history is
rejected. The full Lead5m future-OOS test target passed 15/15 after the repair.

Dry-run source high-water evidence captured immediately before initialization:

- active source: `/Users/dongqing/trading_system/logs/poly_two_leg_markouts_v4.csv`;
- file lines: 5,229 including the header (5,228 data rows);
- file size: 26,510,054 bytes;
- active-file SHA-256 at the dry-run boundary:
  `04e6d37ff38251af7035aa99569b878c1f6c1197d44acbe73bc081225fcf54ff`;
- frozen reference-prefix SHA-256:
  `f8cec15da5cf8b0075e22084058f1446d9c0a46da6e6bd10172958443aa463c2`;
- dry-run directory: `/private/tmp/lead5m-oos-dryrun.juM7RE`;
- dry-run freeze: `1786481506000` ms (`2026-08-12 04:51:46 +08:00`);
- dry-run identity:
  `sha256:507ad6bdd82e272f33c0f546910103e54873e67328e0b1dd62c476e69ae589a2`.

The dry-run update audited 5,133 parseable source rows and admitted zero
events. It rejected 3,846 non-M0 rows and 1,287 M0 rows whose targets were not
strictly after the freeze. The loader also reported 95 pre-existing invalid
source rows. No events CSV or model JSON was created, and the state/report
identity hashes matched.

The permanent research-only boundary was then created exactly once:

- output directory:
  `/Users/dongqing/trading_system/logs/lead5m_future_oos_v1`;
- frozen at: `1786481866905` ms (`2026-08-12 04:57:46.905 +08:00`);
- frozen identity:
  `sha256:95995f253765a45a186a45fee59fc3770d1a6526ff61d8c82da4473f36401c0c`;
- reference manifest:
  `sha256:7bc13d8fe18a5ae4de2a171eeba3e14bbc400a254f379fb6c6d5ea370fe601c7`;
- first update: 0 admitted events, state `等待未来样本`;
- initial audit: 5,133 rows, 3,846 non-M0 rejections, and 1,287
  target-not-strictly-future rejections;
- no events CSV, calibrated model, Paper registration, Live registration, or
  execution artifact was produced.

Before and after the freeze, `config.yaml` remained at
`0d8c4f4e9deea6c7f6a0e24bc9edf6d130cc118cda1c18aa9f0faf83157a3f65`
and the configured Crowd Entry v6 artifact remained at
`ba253e7823a407b4d4288d65050bc970451fea322f20f7a223c7ec7ed11b0e33`.
The configured legacy Poly Markov, cross-market fusion, and ten-minute fair
model files were absent both before and after the operation. This confirms the
freeze touched only the new research validation directory.

## Archive And Retrain

Source samples are append-only and must not be deleted. Before intentionally
replacing a configured model:

1. record the source CSV hash and row count;
2. copy the current model and validation JSON files into a timestamped research
   artifact directory;
3. verify the archive is readable;
4. run training with temporary output paths first;
5. inspect rejection counts, historical-holdout metrics, calibration slope,
   and Poly matched-event coverage;
6. replace configured research artifacts only with a structurally valid
   candidate under the same declared protocol.

A lower-complexity model, feature selection rule, or different regularization
policy is a new predeclared protocol and needs its own chronological historical
holdout and future OOS validation. It must not be selected after reading the
current historical outcomes and then reported as untouched OOS evidence.
