use super::*;

pub fn build_lead5m_future_report(
    identity: &Lead5mFutureIdentityV1,
    events: &[Lead5mFutureEventV1],
) -> Lead5mFutureReportV1 {
    build_lead5m_future_report_with_audit(identity, events, 0, BTreeMap::new(), BTreeMap::new())
}

pub(super) fn build_lead5m_future_report_with_audit(
    identity: &Lead5mFutureIdentityV1,
    events: &[Lead5mFutureEventV1],
    source_parser_rejected_rows: usize,
    source_parser_rejection_counts: BTreeMap<PolyTwoLegParseRejectionReasonV1, usize>,
    rejection_counts: BTreeMap<Lead5mFutureRejectionReasonV1, usize>,
) -> Lead5mFutureReportV1 {
    let mut ordered = events.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|event| event.target_ms);
    let first_target_ms = ordered.first().map(|event| event.target_ms);
    let last_target_ms = ordered.last().map(|event| event.target_ms);
    let elapsed_hours = first_target_ms
        .zip(last_target_ms)
        .map(|(first, last)| last.saturating_sub(first) as f64 / 3_600_000.0)
        .unwrap_or(0.0);
    let active_quote = future_metric(&ordered, |event| event.active_leg_up_probability);
    let fixed_half = future_metric(&ordered, |_| identity.fixed_half_probability);
    let frozen_training_rate = future_metric(&ordered, |_| identity.frozen_training_rate);
    let raw_structural = future_metric(&ordered, |event| event.raw_structural_up_probability);
    let calibration = future_calibration(&ordered);
    let mut session_counts = BTreeMap::new();
    let mut volatility_counts = BTreeMap::new();
    let mut slice_events = BTreeMap::<String, Vec<&Lead5mFutureEventV1>>::new();
    for event in &ordered {
        *session_counts.entry(event.session).or_default() += 1;
        *volatility_counts
            .entry(event.volatility_bucket)
            .or_default() += 1;
        slice_events
            .entry(format!("session:{}", session_label(event.session)))
            .or_default()
            .push(event);
        slice_events
            .entry(format!(
                "volatility:{}",
                volatility_label(event.volatility_bucket)
            ))
            .or_default()
            .push(event);
    }
    let slice_metrics = slice_events
        .into_iter()
        .map(|(label, events)| {
            let metrics = future_metric(&events, |event| event.active_leg_up_probability);
            (label, metrics)
        })
        .collect::<BTreeMap<_, _>>();
    let bootstrap = future_block_bootstrap(identity, &ordered);
    let requirements = &identity.requirements;
    let mut blockers = Vec::new();
    if ordered.is_empty() {
        blockers.push("waiting_for_strictly_post_freeze_events".into());
    }
    if ordered.len() < requirements.min_future_events {
        blockers.push(format!("future_events<{}", requirements.min_future_events));
    }
    if elapsed_hours < requirements.min_future_span_hours as f64 {
        blockers.push(format!(
            "future_span_hours<{}",
            requirements.min_future_span_hours
        ));
    }
    for session in [
        Lead5mFutureSessionV1::Asia,
        Lead5mFutureSessionV1::Europe,
        Lead5mFutureSessionV1::Us,
    ] {
        if session_counts.get(&session).copied().unwrap_or(0) < requirements.min_events_per_session
        {
            blockers.push(format!(
                "session:{}_events<{}",
                session_label(session),
                requirements.min_events_per_session
            ));
        }
    }
    for bucket in [
        Lead5mFutureVolatilityBucketV1::Low,
        Lead5mFutureVolatilityBucketV1::Mid,
        Lead5mFutureVolatilityBucketV1::High,
    ] {
        if volatility_counts.get(&bucket).copied().unwrap_or(0)
            < requirements.min_events_per_volatility_bucket
        {
            blockers.push(format!(
                "volatility:{}_events<{}",
                volatility_label(bucket),
                requirements.min_events_per_volatility_bucket
            ));
        }
    }
    if active_quote
        .auc
        .is_none_or(|auc| auc < requirements.min_auc)
    {
        blockers.push(format!("active_quote_auc<{}", requirements.min_auc));
    }
    apply_score_gates(
        "fixed_half",
        &active_quote,
        &fixed_half,
        &bootstrap,
        &mut blockers,
    );
    apply_score_gates(
        "frozen_training_rate",
        &active_quote,
        &frozen_training_rate,
        &bootstrap,
        &mut blockers,
    );
    apply_score_gates(
        "raw_structural",
        &active_quote,
        &raw_structural,
        &bootstrap,
        &mut blockers,
    );
    if bootstrap
        .auc
        .as_ref()
        .is_none_or(|interval| interval.lower <= 0.5)
    {
        blockers.push("active_quote_auc_bootstrap_lower<=0.5".into());
    }
    if calibration.ece > requirements.max_ece {
        blockers.push("active_quote_ece_above_limit".into());
    }
    if calibration.slope.is_none_or(|slope| {
        slope < requirements.min_calibration_slope || slope > requirements.max_calibration_slope
    }) {
        blockers.push("active_quote_calibration_slope_out_of_range".into());
    }
    if calibration
        .intercept
        .is_none_or(|intercept| intercept.abs() > requirements.max_abs_calibration_intercept)
    {
        blockers.push("active_quote_calibration_intercept_out_of_range".into());
    }
    if calibration.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    } else if calibration
        .high_confidence_wrong_rate
        .is_none_or(|wrong_rate| {
            wrong_rate > requirements.max_high_confidence_wrong_rate + f64::EPSILON
        })
    {
        blockers.push("high_confidence_wrong_rate_above_limit".into());
    }
    for (label, metrics) in &slice_metrics {
        if metrics.events >= requirements.min_slice_events
            && metrics.brier > active_quote.brier + requirements.max_slice_brier_regression
        {
            blockers.push(format!("slice_brier_regression:{label}"));
        }
    }
    blockers.sort();
    blockers.dedup();
    let coverage_complete = ordered.len() >= requirements.min_future_events
        && elapsed_hours >= requirements.min_future_span_hours as f64
        && [
            Lead5mFutureSessionV1::Asia,
            Lead5mFutureSessionV1::Europe,
            Lead5mFutureSessionV1::Us,
        ]
        .into_iter()
        .all(|session| {
            session_counts.get(&session).copied().unwrap_or(0)
                >= requirements.min_events_per_session
        })
        && [
            Lead5mFutureVolatilityBucketV1::Low,
            Lead5mFutureVolatilityBucketV1::Mid,
            Lead5mFutureVolatilityBucketV1::High,
        ]
        .into_iter()
        .all(|bucket| {
            volatility_counts.get(&bucket).copied().unwrap_or(0)
                >= requirements.min_events_per_volatility_bucket
        });
    let readiness = if ordered.is_empty() {
        Lead5mFutureReadinessV1::WaitingFutureSamples
    } else if blockers.is_empty() {
        Lead5mFutureReadinessV1::RankingSignalPassed
    } else if coverage_complete {
        Lead5mFutureReadinessV1::SignalFailed
    } else {
        Lead5mFutureReadinessV1::Accumulating
    };
    Lead5mFutureReportV1 {
        schema_version: "ten_minute_m0_lead5m_future_report.v1".into(),
        identity_sha256: format!(
            "sha256:{}",
            sha256_hex(&serde_json::to_vec(identity).unwrap_or_default())
        ),
        readiness,
        admitted_events: ordered.len(),
        first_target_ms,
        last_target_ms,
        elapsed_hours,
        session_counts,
        volatility_counts,
        active_quote,
        fixed_half,
        frozen_training_rate,
        raw_structural,
        calibration,
        slice_metrics,
        bootstrap,
        source_parser_rejected_rows,
        source_parser_rejection_counts,
        rejection_counts,
        blockers,
    }
}

fn apply_score_gates(
    baseline: &str,
    active: &Lead5mFutureMetricV1,
    comparison: &Lead5mFutureMetricV1,
    bootstrap: &Lead5mFutureBootstrapV1,
    blockers: &mut Vec<String>,
) {
    if active.brier >= comparison.brier {
        blockers.push(format!("active_quote_brier_not_better_than_{baseline}"));
    }
    if active.log_loss >= comparison.log_loss {
        blockers.push(format!("active_quote_log_loss_not_better_than_{baseline}"));
    }
    if bootstrap
        .brier_improvement
        .get(baseline)
        .is_none_or(|interval| interval.lower <= 0.0)
    {
        blockers.push(format!(
            "active_quote_brier_bootstrap_not_better_than_{baseline}"
        ));
    }
    if bootstrap
        .log_loss_improvement
        .get(baseline)
        .is_none_or(|interval| interval.lower <= 0.0)
    {
        blockers.push(format!(
            "active_quote_log_loss_bootstrap_not_better_than_{baseline}"
        ));
    }
}

fn future_metric(
    events: &[&Lead5mFutureEventV1],
    probability: impl Fn(&Lead5mFutureEventV1) -> f64,
) -> Lead5mFutureMetricV1 {
    if events.is_empty() {
        return Lead5mFutureMetricV1::default();
    }
    let pairs = events
        .iter()
        .map(|event| (probability(event), event.actual_up))
        .collect::<Vec<_>>();
    let count = pairs.len() as f64;
    Lead5mFutureMetricV1 {
        events: pairs.len(),
        brier: pairs
            .iter()
            .map(|(probability, actual)| (probability - actual).powi(2))
            .sum::<f64>()
            / count,
        log_loss: pairs
            .iter()
            .map(|(probability, actual)| binary_log_loss(*probability, *actual))
            .sum::<f64>()
            / count,
        auc: binary_auc(&pairs),
    }
}

fn future_calibration(events: &[&Lead5mFutureEventV1]) -> Lead5mFutureCalibrationV1 {
    if events.is_empty() {
        return Lead5mFutureCalibrationV1::default();
    }
    let mut bins = vec![(0_usize, 0.0_f64, 0.0_f64); 10];
    for event in events {
        let index = ((event.active_leg_up_probability * 10.0).floor() as usize).min(9);
        bins[index].0 += 1;
        bins[index].1 += event.active_leg_up_probability;
        bins[index].2 += event.actual_up;
    }
    let ece = bins
        .into_iter()
        .filter(|(count, _, _)| *count > 0)
        .map(|(count, probability, actual)| {
            count as f64 / events.len() as f64
                * (probability / count as f64 - actual / count as f64).abs()
        })
        .sum();
    let design = events
        .iter()
        .map(|event| {
            let probability = event.active_leg_up_probability.clamp(1e-6, 1.0 - 1e-6);
            vec![1.0, (probability / (1.0 - probability)).ln()]
        })
        .collect::<Vec<_>>();
    let outcomes = events
        .iter()
        .map(|event| event.actual_up)
        .collect::<Vec<_>>();
    let weights = vec![1.0; events.len()];
    let calibration_config = GamTrainingConfig {
        max_iterations: 200,
        learning_rate: 1.0,
        l2_penalty: 1e-4,
        convergence_tolerance: 1e-7,
        ..Default::default()
    };
    let (intercept, slope) =
        fit_weighted_logistic(&design, &outcomes, &weights, 1e-4, &calibration_config)
            .ok()
            .filter(|coefficients| coefficients.len() == 2)
            .map(|coefficients| (Some(coefficients[0]), Some(coefficients[1])))
            .unwrap_or((None, None));
    let high = events
        .iter()
        .filter(|event| {
            event.active_leg_up_probability >= 0.65 || event.active_leg_up_probability <= 0.35
        })
        .copied()
        .collect::<Vec<_>>();
    let high_confidence_accuracy = (!high.is_empty()).then(|| {
        high.iter()
            .filter(|event| (event.active_leg_up_probability >= 0.5) == (event.actual_up >= 0.5))
            .count() as f64
            / high.len() as f64
    });
    let high_confidence_mean_confidence = (!high.is_empty()).then(|| {
        high.iter()
            .map(|event| {
                event
                    .active_leg_up_probability
                    .max(1.0 - event.active_leg_up_probability)
            })
            .sum::<f64>()
            / high.len() as f64
    });
    Lead5mFutureCalibrationV1 {
        ece,
        intercept,
        slope,
        high_confidence_events: high.len(),
        high_confidence_accuracy,
        high_confidence_mean_confidence,
        high_confidence_calibration_gap: high_confidence_accuracy
            .zip(high_confidence_mean_confidence)
            .map(|(accuracy, confidence)| (accuracy - confidence).abs()),
        high_confidence_wrong_rate: high_confidence_accuracy.map(|accuracy| 1.0 - accuracy),
    }
}

fn future_block_bootstrap(
    identity: &Lead5mFutureIdentityV1,
    events: &[&Lead5mFutureEventV1],
) -> Lead5mFutureBootstrapV1 {
    let mut blocks = BTreeMap::<i64, Vec<&Lead5mFutureEventV1>>::new();
    for event in events {
        blocks
            .entry(event.target_ms.div_euclid(3_600_000))
            .or_default()
            .push(event);
    }
    let blocks = blocks.into_values().collect::<Vec<_>>();
    let iterations = identity.requirements.bootstrap_iterations;
    if blocks.is_empty() || iterations == 0 {
        return Lead5mFutureBootstrapV1 {
            hour_blocks: blocks.len(),
            iterations,
            ..Default::default()
        };
    }
    let mut state = identity.requirements.bootstrap_seed;
    let mut auc_values = Vec::with_capacity(iterations);
    let mut brier_values = BTreeMap::<String, Vec<f64>>::from([
        ("fixed_half".into(), Vec::with_capacity(iterations)),
        (
            "frozen_training_rate".into(),
            Vec::with_capacity(iterations),
        ),
        ("raw_structural".into(), Vec::with_capacity(iterations)),
    ]);
    let mut log_loss_values = brier_values.clone();
    for _ in 0..iterations {
        let mut sample = Vec::new();
        for _ in 0..blocks.len() {
            state = xorshift64(state);
            sample.extend(blocks[state as usize % blocks.len()].iter().copied());
        }
        let active = future_metric(&sample, |event| event.active_leg_up_probability);
        if let Some(auc) = active.auc {
            auc_values.push(auc);
        }
        for (label, baseline) in [
            (
                "fixed_half",
                future_metric(&sample, |_| identity.fixed_half_probability),
            ),
            (
                "frozen_training_rate",
                future_metric(&sample, |_| identity.frozen_training_rate),
            ),
            (
                "raw_structural",
                future_metric(&sample, |event| event.raw_structural_up_probability),
            ),
        ] {
            brier_values
                .get_mut(label)
                .expect("known bootstrap baseline")
                .push(baseline.brier - active.brier);
            log_loss_values
                .get_mut(label)
                .expect("known bootstrap baseline")
                .push(baseline.log_loss - active.log_loss);
        }
    }
    Lead5mFutureBootstrapV1 {
        hour_blocks: blocks.len(),
        iterations,
        auc: confidence_interval(auc_values),
        brier_improvement: brier_values
            .into_iter()
            .filter_map(|(label, values)| confidence_interval(values).map(|ci| (label, ci)))
            .collect(),
        log_loss_improvement: log_loss_values
            .into_iter()
            .filter_map(|(label, values)| confidence_interval(values).map(|ci| (label, ci)))
            .collect(),
    }
}

fn confidence_interval(mut values: Vec<f64>) -> Option<Lead5mFutureIntervalV1> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let last = values.len() - 1;
    let lower = values[last * 25 / 1_000];
    let upper = values[(last * 975).div_ceil(1_000)];
    Some(Lead5mFutureIntervalV1 { lower, upper })
}

fn binary_auc(pairs: &[(f64, f64)]) -> Option<f64> {
    let positives = pairs.iter().filter(|(_, actual)| *actual >= 0.5).count();
    let negatives = pairs.len().saturating_sub(positives);
    if positives == 0 || negatives == 0 {
        return None;
    }
    let mut ordered = pairs.to_vec();
    ordered.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut rank_sum = 0.0;
    let mut index = 0;
    while index < ordered.len() {
        let mut end = index + 1;
        while end < ordered.len() && ordered[end].0 == ordered[index].0 {
            end += 1;
        }
        let average_rank = (index + 1 + end) as f64 / 2.0;
        rank_sum += ordered[index..end]
            .iter()
            .filter(|(_, actual)| *actual >= 0.5)
            .count() as f64
            * average_rank;
        index = end;
    }
    Some(
        (rank_sum - positives as f64 * (positives + 1) as f64 / 2.0)
            / (positives * negatives) as f64,
    )
}

fn binary_log_loss(probability: f64, actual: f64) -> f64 {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
}

fn xorshift64(mut state: u64) -> u64 {
    if state == 0 {
        state = 0x9e37_79b9_7f4a_7c15;
    }
    state ^= state << 13;
    state ^= state >> 7;
    state ^ (state << 17)
}

fn session_label(session: Lead5mFutureSessionV1) -> &'static str {
    match session {
        Lead5mFutureSessionV1::Asia => "asia",
        Lead5mFutureSessionV1::Europe => "europe",
        Lead5mFutureSessionV1::Us => "us",
    }
}

fn volatility_label(bucket: Lead5mFutureVolatilityBucketV1) -> &'static str {
    match bucket {
        Lead5mFutureVolatilityBucketV1::Low => "low",
        Lead5mFutureVolatilityBucketV1::Mid => "mid",
        Lead5mFutureVolatilityBucketV1::High => "high",
    }
}
