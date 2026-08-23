use super::*;

pub(super) fn fit_channel(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    train: &[M0TrainingRow],
    calibration: &[M0TrainingRow],
    sealed_oos: &[M0TrainingRow],
    protocol_hash: &str,
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<(FrozenM0ProbabilityModelV1, Vec<M0ScoredEvent>)> {
    let raw_training_oof =
        expanding_training_oof(kind, family, train, config, eligible_internal_features)?;
    ensure!(
        !raw_training_oof.is_empty(),
        "M0 expanding OOF calibration cohort is empty"
    );
    let specs = freeze_m0_candidate_feature_specs_with_eligible(
        kind,
        family,
        train,
        eligible_internal_features,
    );
    ensure!(!specs.is_empty(), "M0 feature specifications are empty");
    let coefficients = fit_channel_coefficients(kind, train, &specs, config)?;
    let platt_design = raw_training_oof
        .iter()
        .map(|observation| vec![1.0, observation.raw_logit])
        .collect::<Vec<_>>();
    let outcomes = raw_training_oof
        .iter()
        .map(|observation| observation.event.actual_up)
        .collect::<Vec<_>>();
    let weights = vec![1.0; raw_training_oof.len()];
    let platt = fit_weighted_logistic(&platt_design, &outcomes, &weights, 1e-4, &config.optimizer)?;
    ensure!(
        platt.len() == 2 && platt[1] > 0.0,
        "M0 Platt slope must be positive"
    );
    let training_oof = raw_training_oof
        .into_iter()
        .map(|mut observation| {
            observation.event.probability =
                sigmoid_local(platt[0] + platt[1] * observation.raw_logit);
            observation.event
        })
        .collect::<Vec<_>>();
    let training_through_ms = train
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 training cohort is empty")?;
    let calibration_through_ms = calibration
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 calibration cohort is empty")?;
    let sealed_oos_through_ms = sealed_oos
        .iter()
        .map(|row| row.target_ms)
        .max()
        .context("M0 sealed OOS cohort is empty")?;
    let (volatility_low_upper, volatility_mid_upper) = volatility_tertiles(train);
    let identity = serde_json::to_vec(&(
        kind,
        family,
        protocol_hash,
        training_through_ms,
        &specs,
        &coefficients,
        &platt,
    ))?;
    let model_version = format!("m0-gam-platt-v1-{}", sha256_hex(&identity));
    Ok((
        FrozenM0ProbabilityModelV1 {
            schema_version: "ten-minute-m0-probability-model.v1".to_string(),
            model_version,
            model_kind: kind,
            protocol_hash: protocol_hash.to_string(),
            trained_through_ms: training_through_ms,
            feature_specs: specs,
            coefficients,
            platt_intercept: platt[0],
            platt_slope: platt[1],
            training_summary: M0TrainingSummary {
                selected_candidate: family,
                independent_events: train.len() + calibration.len(),
                training_rows: train.len(),
                training_oof_rows: training_oof.len(),
                calibration_rows: calibration.len(),
                sealed_oos_rows: sealed_oos.len(),
                training_through_ms,
                calibration_through_ms,
                sealed_oos_through_ms,
                volatility_low_upper,
                volatility_mid_upper,
            },
        },
        training_oof,
    ))
}

#[derive(Debug, Clone)]
struct M0RawOofEvent {
    event: M0ScoredEvent,
    raw_logit: f64,
}

fn expanding_training_oof(
    kind: M0ModelKind,
    family: M0CandidateFamily,
    train: &[M0TrainingRow],
    config: &M0TrainingConfig,
    eligible_internal_features: &BTreeSet<M0InternalFeature>,
) -> anyhow::Result<Vec<M0RawOofEvent>> {
    let start = config
        .optimizer
        .min_fold_training_events
        .max(3)
        .min(train.len());
    if start >= train.len() || config.optimizer.oof_folds == 0 {
        return Ok(Vec::new());
    }
    let chunk = (train.len() - start)
        .div_ceil(config.optimizer.oof_folds)
        .max(1);
    let mut scored = Vec::new();
    let mut validation_start = start;
    while validation_start < train.len() {
        let validation_end = (validation_start + chunk).min(train.len());
        let prior = &train[..validation_start];
        let specs = freeze_m0_candidate_feature_specs_with_eligible(
            kind,
            family,
            prior,
            eligible_internal_features,
        );
        if specs.is_empty() {
            validation_start = validation_end;
            continue;
        }
        let coefficients = fit_channel_coefficients(kind, prior, &specs, config)?;
        for row in &train[validation_start..validation_end] {
            let input = row_input(row, kind).context("M0 OOF channel input unavailable")?;
            let encoded = encode_m0_feature_specs(&specs, input)?;
            let raw_logit = dot(&encoded, &coefficients)?;
            scored.push(M0RawOofEvent {
                event: scored_event(row, sigmoid_local(raw_logit)),
                raw_logit,
            });
        }
        validation_start = validation_end;
    }
    Ok(scored)
}

fn fit_channel_coefficients(
    kind: M0ModelKind,
    rows: &[M0TrainingRow],
    specs: &[FrozenM0Feature],
    config: &M0TrainingConfig,
) -> anyhow::Result<Vec<f64>> {
    let design = rows
        .iter()
        .map(|row| {
            let input = row_input(row, kind).context("M0 channel input is unavailable")?;
            encode_m0_feature_specs(specs, input)
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let outcomes = rows.iter().map(|row| row.actual_up).collect::<Vec<_>>();
    let weights = vec![1.0; rows.len()];
    fit_weighted_logistic(
        &design,
        &outcomes,
        &weights,
        config.optimizer.l2_penalty,
        &config.optimizer,
    )
}

pub(super) fn score_rows(
    model: &FrozenM0ProbabilityModelV1,
    kind: M0ModelKind,
    rows: &[M0TrainingRow],
) -> anyhow::Result<Vec<M0ScoredEvent>> {
    rows.iter()
        .filter(|row| row.sample_time_ms > model.trained_through_ms)
        .map(|row| {
            let input = row_input(row, kind).context("M0 scoring channel input unavailable")?;
            let prediction = predict_m0_probability(model, input, row.sample_time_ms)?;
            Ok(scored_event(row, prediction.up_probability))
        })
        .collect()
}

fn scored_event(row: &M0TrainingRow, probability: f64) -> M0ScoredEvent {
    M0ScoredEvent {
        event_cluster_id: row.event_cluster_id.clone(),
        sample_time_ms: row.sample_time_ms,
        target_ms: row.target_ms,
        probability,
        raw_structural_up_probability: row.raw_structural_up_probability,
        actual_up: row.actual_up,
        flat: row.flat,
        remaining_volatility_bps: row
            .internal
            .numeric(M0InternalFeature::RemainingVolatilityBps),
        internal_missing_count: M0InternalFeature::ALL
            .iter()
            .filter(|feature| !row.internal.values.contains_key(feature))
            .count(),
    }
}

fn row_input(row: &M0TrainingRow, kind: M0ModelKind) -> Option<M0ProbabilityInput<'_>> {
    match kind {
        M0ModelKind::Internal => Some(M0ProbabilityInput::Internal(&row.internal)),
        M0ModelKind::PolyChallenger => row.poly.as_ref().map(M0ProbabilityInput::Poly),
        M0ModelKind::Lead5mChallenger => row.lead5m.as_ref().map(M0ProbabilityInput::Lead5m),
    }
}
