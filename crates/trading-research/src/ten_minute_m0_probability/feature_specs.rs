use super::*;

pub fn freeze_m0_candidate_feature_specs(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    rows: &[M0TrainingRow],
) -> Vec<FrozenM0Feature> {
    freeze_m0_candidate_feature_specs_with_eligible(
        kind,
        family,
        rows,
        &M0InternalFeature::ALL.into_iter().collect(),
    )
}

pub fn freeze_m0_candidate_feature_specs_with_eligible(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    rows: &[M0TrainingRow],
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> Vec<FrozenM0Feature> {
    let mut specs = Vec::new();
    let internal_features = match family {
        M0CandidateFamily::CoreLinear => CORE_INTERNAL_FEATURES.as_slice(),
        M0CandidateFamily::AllLinear | M0CandidateFamily::FullGam => {
            M0InternalFeature::ALL.as_slice()
        }
    };
    for &feature in internal_features {
        if !eligible_internal_features.contains(&feature) {
            continue;
        }
        let model_feature = M0ModelFeature::Internal(feature);
        if feature.is_categorical() {
            let levels = rows
                .iter()
                .filter_map(|row| match row.internal.values.get(&feature) {
                    Some(M0FeatureValue::Category(value)) => Some(value.clone()),
                    _ => None,
                })
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            if !levels.is_empty() {
                specs.push(FrozenM0Feature::Categorical {
                    feature: model_feature,
                    levels,
                });
            }
        } else {
            push_numeric_spec(
                &mut specs,
                model_feature,
                rows.iter().filter_map(|row| row.internal.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    if kind == M0ModelKind::PolyChallenger {
        for feature in M0PolyFeature::ALL {
            push_numeric_spec(
                &mut specs,
                M0ModelFeature::Poly(feature),
                rows.iter()
                    .filter_map(|row| row.poly.as_ref()?.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    if kind == M0ModelKind::Lead5mChallenger {
        for feature in M0Lead5mFeature::ALL {
            push_numeric_spec(
                &mut specs,
                M0ModelFeature::Lead5m(feature),
                rows.iter()
                    .filter_map(|row| row.lead5m.as_ref()?.numeric(feature)),
                family == M0CandidateFamily::FullGam,
            );
        }
    }
    specs
}

pub(super) fn push_numeric_spec(
    specs: &mut Vec<FrozenM0Feature>,
    feature: M0ModelFeature,
    values: impl Iterator<Item = f64>,
    with_knots: bool,
) {
    let mut values = values.filter(|value| value.is_finite()).collect::<Vec<_>>();
    if values.len() < 3 {
        return;
    }
    values.sort_by(f64::total_cmp);
    let median = quantile(&values, 0.5);
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let variance = values
        .iter()
        .map(|value| (value - mean).powi(2))
        .sum::<f64>()
        / values.len() as f64;
    let scale = variance.sqrt().max(1e-9);
    let mut knots = if with_knots {
        [0.25, 0.5, 0.75]
            .into_iter()
            .map(|q| (quantile(&values, q) - median) / scale)
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    knots.sort_by(f64::total_cmp);
    knots.dedup_by(|left, right| (*left - *right).abs() < 1e-12);
    specs.push(FrozenM0Feature::Numeric {
        feature,
        median,
        scale,
        knots,
    });
}

pub(super) fn volatility_tertiles(rows: &[M0TrainingRow]) -> (Option<f64>, Option<f64>) {
    let mut values = rows
        .iter()
        .filter_map(|row| {
            row.internal
                .numeric(M0InternalFeature::RemainingVolatilityBps)
        })
        .filter(|value| value.is_finite())
        .collect::<Vec<_>>();
    if values.len() < 3 {
        return (None, None);
    }
    values.sort_by(f64::total_cmp);
    (
        Some(quantile(&values, 1.0 / 3.0)),
        Some(quantile(&values, 2.0 / 3.0)),
    )
}

pub(super) fn quantile(values: &[f64], q: f64) -> f64 {
    values[((values.len() - 1) as f64 * q).round() as usize]
}

pub(super) fn dot(left: &[f64], right: &[f64]) -> anyhow::Result<f64> {
    ensure!(left.len() == right.len(), "M0 model coefficient mismatch");
    let value = left.iter().zip(right).map(|(a, b)| a * b).sum::<f64>();
    ensure!(value.is_finite(), "M0 model logit is not finite");
    Ok(value)
}

pub(super) fn sigmoid_local(value: f64) -> f64 {
    let value = value.clamp(-35.0, 35.0);
    1.0 / (1.0 + (-value).exp())
}
