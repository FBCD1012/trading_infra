use super::*;

pub fn transform_path_risk_features(
    recipe: &PathRiskFeatureRecipe,
    phase: PathRiskPhase,
    raw_names: &[String],
    raw_values: &[Option<f64>],
) -> anyhow::Result<Vec<Option<f64>>> {
    ensure!(
        raw_names.len() == raw_values.len(),
        "PathRisk structural raw feature count mismatch"
    );
    ensure!(
        recipe.source_feature_names
            == PATH_RISK_FEATURE_NAMES
                .iter()
                .map(|name| (*name).to_string())
                .collect::<Vec<_>>(),
        "PathRisk structural recipe source contract is unsupported"
    );
    ensure!(
        recipe.transformed_feature_names == recipe.kind.transformed_feature_names(),
        "PathRisk structural recipe output contract is malformed"
    );
    let unique = raw_names.iter().collect::<BTreeSet<_>>();
    ensure!(
        unique.len() == raw_names.len(),
        "PathRisk structural raw features contain duplicates"
    );
    let values = raw_names
        .iter()
        .zip(raw_values)
        .map(|(name, value)| (name.as_str(), *value))
        .collect::<BTreeMap<_, _>>();
    for required in PATH_RISK_FEATURE_NAMES {
        ensure!(
            values.contains_key(required),
            "PathRisk structural raw feature `{required}` is missing"
        );
    }
    let value = |name: &str| values.get(name).copied().flatten();
    let mut transformed = STABLE_FEATURE_NAMES
        .iter()
        .map(|name| value(name))
        .collect::<Vec<_>>();

    match recipe.kind {
        PathRiskVariantKind::Stable => {}
        PathRiskVariantKind::Shape => {
            for name in [
                "price_change_10s_bps",
                "price_change_30s_bps",
                "price_change_60s_bps",
                "price_change_180s_bps",
            ] {
                transformed.push(value(name).map(f64::abs));
            }
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "price_change_60s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(
                &value,
                "price_change_30s_bps",
                "price_change_180s_bps",
                |a, b| a - b,
            ));
            transformed.push(binary(&value, "cvd_delta_10s", "cvd_delta_60s", |a, b| {
                a - b
            }));
            transformed.push(binary(
                &value,
                "price_change_10s_bps",
                "cvd_delta_10s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_60s_bps",
                "cvd_delta_60s",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "price_change_180s_bps",
                "vp_10m_delta",
                |a, b| a * b,
            ));
            transformed.push(binary(
                &value,
                "flow_decay_score",
                "price_change_60s_bps",
                |a, b| a * b.abs(),
            ));
        }
        PathRiskVariantKind::Pooled => {
            let phase_indicator = if phase == PathRiskPhase::Seconds180 {
                1.0
            } else {
                0.0
            };
            transformed.push(Some(phase_indicator));
            transformed.extend(
                STABLE_FEATURE_NAMES
                    .iter()
                    .map(|name| value(name).map(|raw| raw * phase_indicator)),
            );
        }
    }
    ensure!(
        transformed.len() == recipe.transformed_feature_names.len(),
        "PathRisk structural transformed feature count mismatch"
    );
    Ok(transformed)
}

pub(super) fn binary(
    value: &impl Fn(&str) -> Option<f64>,
    left: &str,
    right: &str,
    operation: impl FnOnce(f64, f64) -> f64,
) -> Option<f64> {
    Some(operation(value(left)?, value(right)?))
}
