# RAW Direction × Path Interaction Implementation Plan

**Goal:** Rebuild research fusion at minute 3 using the approved bilinear log-odds formula.

**Architecture:** Pure validated logistic/fusion inference in trading-core; RAW dataset loading, nested chronological fits, independent calibration and diagnostic reports in trading-research. A thin research binary initializes Observability. No runtime promotion or old model replacement.

**Tech Stack:** Rust, existing weighted logistic optimizer, quantile boosted stumps, ridge Platt calibration, Infra CSV/atomic JSON/ComputeObserver. No new dependencies.

## Scope and exact training contract

- Frozen RAW path dataset and source settlement SHA256 must match manifest. Direction target is final settlement above T0; flat windows excluded and counted. RAW M2/M3 are newly fitted same-source direction heads, not the old M0-dependent models.
- Base feature contract is the 20 causal RAW path features. Path models retrain using past-only folds; never reuse globally fitted path predictions on their own training windows. Fixed conservative 20 iterations, leaf32, rate0.05, leaf L2=1; direction L2=0.1. The previously chosen global 60-round candidate is not used to generate training-in predictions.
- Chronological seed35%, meta25%, selection10%, calibration10%, diagnostic20%; one independent window embargo at four boundaries. Three expanding meta folds train on prior data only. Selection has past-only bases; final frozen bases trained before calibration, reused unchanged for calibration and diagnostic.
- Fusion inputs: logit M2/M3; nine path outputs (log1p six M3 excursion quantiles, P80 asymmetry, asymmetry change from M2, log P80 width change). Interaction appends each direction logit multiplied by every path field. No redundant M3-minus-M2 logit feature.
- L2 grid0.01/0.1/1 chosen on selection only, separately for additive and interaction variants. Refit fusion on meta+selection, standardization only from fit rows. C is two-parameter monotone ridge Platt on isolated calibration rows. Baselines also get the same calibration opportunity.
- Diagnostic includes M2/M3, additive, interaction raw/calibrated Brier/LogLoss/AUC/ECE, probability distribution, high-confidence error, and identities/cutoffs. No claim of a sealed test: RAW test outcomes and path results already inspected. Future OOS required before claims or promotion.

## Tasks

1. Add red tests: bilinear weight changes with path, invalid inputs/artifacts fail, frozen JSON roundtrip, chronological calibration and base cutoff checks.
2. Implement pure core contracts and research loaders/folds/training; preserve existing dirty work and frozen artifacts.
3. Run focused core/research/bin/architecture tests and workspace checks. Train an immutable candidate on frozen RAW source; hash artifacts, evaluate honestly even if interaction loses.

## Risks

Small meta/calibration samples; strong shared-information correlation; event-time not verified receive-time; legacy semantics; selected-window bias. Formula is a fitted statistical model, not an independence-based Bayes proof or a full path-state distribution.
