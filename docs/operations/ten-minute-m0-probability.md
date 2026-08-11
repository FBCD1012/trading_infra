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
2. Train a frozen M0 candidate manually from settled v4 markouts.
3. Keep the main pipeline running so new M0 predictions can be written.
4. Open the read-only M0 monitor in a separate terminal.

Training:

```bash
target/release/trading_system ten-minute-m0-train \
  --config /Users/dongqing/trading_system/config.yaml \
  --path /Users/dongqing/trading_system/logs/ten_minute_pricing_markouts_v4.csv
```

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
- `sealed OOS`: the final chronological 20% held out during initial fitting.
  This cohort evaluates the candidate but never counts toward the post-freeze
  240-event requirement.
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
  --path /Users/dongqing/trading_system/logs/ten_minute_pricing_markouts_v4.csv \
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
- chronological Internal split: 696 train / 232 calibration / 233 sealed OOS;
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
- chronological split: 704 train / 234 selection / 236 sealed OOS;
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

## Archive And Retrain

Source samples are append-only and must not be deleted. Before intentionally
replacing a configured model:

1. record the source CSV hash and row count;
2. copy the current model and validation JSON files into a timestamped research
   artifact directory;
3. verify the archive is readable;
4. run training with temporary output paths first;
5. inspect rejection counts, sealed OOS metrics, calibration slope, and Poly
   matched-event coverage;
6. replace configured research artifacts only with a structurally valid
   candidate under the same declared protocol.

A lower-complexity model, feature selection rule, or different regularization
policy is a new predeclared protocol and needs its own chronological sealed and
future OOS validation. It must not be selected after reading the current sealed
outcomes and then reported as untouched OOS evidence.
