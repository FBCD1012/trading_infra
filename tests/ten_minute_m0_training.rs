use std::collections::{BTreeMap, BTreeSet};

use trading_system::{
    alpha::ten_minute_m0_probability::{
        M0CandidateFamily, M0ModelFeature, M0ModelKind, M0ProbabilityInput, predict_m0_probability,
    },
    features::ten_minute_m0_probability::{M0FeatureValue, M0InternalFeature, M0InternalInput},
    research::{
        ten_minute_fair_value::GamTrainingConfig,
        ten_minute_m0_probability::{
            M0TrainingConfig, M0TrainingRow, chronological_m0_split,
            freeze_m0_candidate_feature_specs, freeze_m0_candidate_feature_specs_with_eligible,
            train_m0_models,
        },
    },
};

fn row(event: usize, z: f64, up_win: bool) -> M0TrainingRow {
    let target_ms = 1_800_000_000_000 + event as i64 * 600_000;
    M0TrainingRow {
        event_cluster_id: format!("event-{event:04}"),
        sample_time_ms: target_ms - 600_000,
        target_ms,
        sample_minute: 0,
        internal: M0InternalInput {
            generated_at_ms: target_ms - 600_000,
            values: BTreeMap::from([
                (M0InternalFeature::ZToStrike, M0FeatureValue::Numeric(z)),
                (
                    M0InternalFeature::RemainingVolatilityBps,
                    M0FeatureValue::Numeric(8.0 + event as f64 % 3.0),
                ),
            ]),
        },
        poly: None,
        lead5m: None,
        raw_structural_up_probability: 0.5,
        actual_up: f64::from(up_win),
        flat: false,
    }
}

#[test]
fn quality_gate_excludes_ineligible_internal_features_from_every_candidate() {
    let mut rows = nonlinear_rows(100);
    for (event, row) in rows.iter_mut().enumerate() {
        for feature in M0InternalFeature::ALL {
            row.internal.values.entry(feature).or_insert_with(|| {
                if feature.is_categorical() {
                    M0FeatureValue::Category(format!("level-{}", event % 2))
                } else {
                    M0FeatureValue::Numeric(event as f64 + feature as usize as f64 / 100.0)
                }
            });
        }
    }
    let blocked = BTreeSet::from([
        M0InternalFeature::AbsorptionScore,
        M0InternalFeature::RefillScore,
        M0InternalFeature::RealizedVolatility60sBps,
        M0InternalFeature::MlofiL5,
        M0InternalFeature::CancelExecuteImbalance,
    ]);
    let eligible = M0InternalFeature::ALL
        .into_iter()
        .filter(|feature| !blocked.contains(feature))
        .collect::<BTreeSet<_>>();

    for family in M0CandidateFamily::ALL {
        let specs = freeze_m0_candidate_feature_specs_with_eligible(
            M0ModelKind::Internal,
            family,
            &rows,
            &eligible,
        );
        assert!(specs.iter().all(|spec| match spec.feature() {
            M0ModelFeature::Internal(feature) => !blocked.contains(&feature),
            M0ModelFeature::Poly(_) | M0ModelFeature::Lead5m(_) => true,
        }));
    }
}

#[test]
fn candidate_families_have_deterministic_complexity() {
    let mut rows = nonlinear_rows(100);
    for (event, row) in rows.iter_mut().enumerate() {
        for feature in M0InternalFeature::ALL {
            row.internal.values.entry(feature).or_insert_with(|| {
                if feature.is_categorical() {
                    M0FeatureValue::Category(format!("level-{}", event % 2))
                } else {
                    M0FeatureValue::Numeric(event as f64 + feature as usize as f64 / 100.0)
                }
            });
        }
    }
    let width = |family| {
        let first = freeze_m0_candidate_feature_specs(M0ModelKind::Internal, family, &rows);
        let second = freeze_m0_candidate_feature_specs(M0ModelKind::Internal, family, &rows);
        assert_eq!(first, second);
        1 + first
            .iter()
            .map(|feature| feature.encoded_width())
            .sum::<usize>()
    };

    let core = width(M0CandidateFamily::CoreLinear);
    let all = width(M0CandidateFamily::AllLinear);
    let gam = width(M0CandidateFamily::FullGam);

    assert!(core < all, "core={core} all={all}");
    assert!(all < gam, "all={all} gam={gam}");
}

fn config() -> M0TrainingConfig {
    M0TrainingConfig {
        train_fraction: 0.60,
        calibration_fraction: 0.20,
        min_training_events: 30,
        min_calibration_events: 10,
        min_sealed_oos_events: 10,
        optimizer: GamTrainingConfig {
            min_training_events: 30,
            oof_folds: 3,
            min_fold_training_events: 10,
            max_iterations: 200,
            learning_rate: 1.0,
            l2_penalty: 0.05,
            convergence_tolerance: 1e-7,
        },
    }
}

fn nonlinear_rows(count: usize) -> Vec<M0TrainingRow> {
    (0..count)
        .map(|event| {
            let z = [-2.0, 0.0, 2.0][event % 3];
            let mostly_up = z != 0.0;
            let up_win = if mostly_up {
                event % 5 != 0
            } else {
                event % 5 == 0
            };
            row(event, z, up_win)
        })
        .collect()
}

fn no_signal_rows(count: usize) -> Vec<M0TrainingRow> {
    (0..count)
        .map(|event| {
            row(
                event,
                if event % 2 == 0 { -1.0 } else { 1.0 },
                event % 4 < 2,
            )
        })
        .collect()
}

fn linear_rows(count: usize) -> Vec<M0TrainingRow> {
    (0..count)
        .map(|event| {
            let positive = event % 2 == 0;
            let up_win = if event % 10 == 0 { !positive } else { positive };
            row(event, if positive { 1.0 } else { -1.0 }, up_win)
        })
        .collect()
}

#[test]
fn candidate_selection_prefers_simpler_family_when_quality_ties() {
    let trained = train_m0_models(&linear_rows(150), "sha256:training-protocol", &config())
        .expect("candidate training");

    assert_eq!(
        trained
            .internal_model
            .as_ref()
            .expect("selected Internal model")
            .training_summary
            .selected_candidate,
        M0CandidateFamily::CoreLinear
    );
}

#[test]
fn candidate_selection_rejects_no_signal_cohort() {
    let trained = train_m0_models(&no_signal_rows(150), "sha256:training-protocol", &config())
        .expect("no-signal audit");

    assert!(trained.internal_model.is_none());
    assert_eq!(trained.internal_candidate_audits.len(), 3);
    assert!(
        trained
            .internal_candidate_audits
            .iter()
            .all(|candidate| !candidate.blockers.is_empty())
    );
}

#[test]
fn chronological_split_is_exact_and_never_crosses_time() {
    let rows = nonlinear_rows(100);

    let split = chronological_m0_split(&rows, &config()).expect("chronological split");

    assert_eq!(split.train.len(), 60);
    assert_eq!(split.calibration.len(), 20);
    assert_eq!(split.sealed_oos.len(), 20);
    assert!(split.train.last().unwrap().target_ms < split.calibration[0].target_ms);
    assert!(split.calibration.last().unwrap().target_ms < split.sealed_oos[0].target_ms);
}

#[test]
fn deterministic_gam_learns_nonlinear_extremes() {
    let rows = nonlinear_rows(150);

    let first =
        train_m0_models(&rows, "sha256:training-protocol", &config()).expect("first training");
    let second =
        train_m0_models(&rows, "sha256:training-protocol", &config()).expect("second training");

    assert_eq!(first.internal_model, second.internal_model);
    let model = first
        .internal_model
        .as_ref()
        .expect("selected Internal model");
    let as_of_ms = model.trained_through_ms + 1;
    let predict = |z| {
        let input = M0InternalInput {
            generated_at_ms: as_of_ms,
            values: BTreeMap::from([
                (M0InternalFeature::ZToStrike, M0FeatureValue::Numeric(z)),
                (
                    M0InternalFeature::RemainingVolatilityBps,
                    M0FeatureValue::Numeric(9.0),
                ),
            ]),
        };
        predict_m0_probability(model, M0ProbabilityInput::Internal(&input), as_of_ms)
            .expect("prediction")
            .up_probability
    };

    assert!(predict(-2.0) > predict(0.0));
    assert!(predict(2.0) > predict(0.0));
}

#[test]
fn sealed_oos_labels_never_change_fitted_artifact() {
    let rows = nonlinear_rows(100);
    let mut changed_sealed = rows.clone();
    for row in &mut changed_sealed[80..] {
        row.actual_up = 1.0 - row.actual_up;
    }

    let original =
        train_m0_models(&rows, "sha256:training-protocol", &config()).expect("original training");
    let changed = train_m0_models(&changed_sealed, "sha256:training-protocol", &config())
        .expect("changed sealed training");

    assert_eq!(original.internal_model, changed.internal_model);
    assert_ne!(original.internal_sealed_oos, changed.internal_sealed_oos);
}

#[test]
fn oof_calibration_ignores_selection_and_sealed_labels() {
    let rows = nonlinear_rows(150);
    let mut changed_future = rows.clone();
    for row in &mut changed_future[90..] {
        row.actual_up = 1.0 - row.actual_up;
    }

    let original =
        train_m0_models(&rows, "sha256:training-protocol", &config()).expect("original training");
    let changed = train_m0_models(&changed_future, "sha256:training-protocol", &config())
        .expect("changed future training");

    assert_eq!(
        original
            .internal_candidate_audits
            .iter()
            .map(|candidate| {
                (
                    &candidate.family,
                    candidate.model_version.as_deref(),
                    candidate.platt_slope,
                )
            })
            .collect::<Vec<_>>(),
        changed
            .internal_candidate_audits
            .iter()
            .map(|candidate| {
                (
                    &candidate.family,
                    candidate.model_version.as_deref(),
                    candidate.platt_slope,
                )
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(
        original
            .internal_model
            .as_ref()
            .expect("original selected model")
            .trained_through_ms,
        rows[89].target_ms
    );
}

#[test]
fn trainer_rejects_any_non_m0_row() {
    let mut rows = nonlinear_rows(100);
    rows[50].sample_minute = 3;

    let error = train_m0_models(&rows, "sha256:training-protocol", &config())
        .expect_err("later phase must fail closed");

    assert!(error.to_string().contains("non-M0"));
}
