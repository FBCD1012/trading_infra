use super::*;
pub fn build_m2_future_report(state: &M2FutureState) -> anyhow::Result<M2FutureReport> {
    validate_identity(&state.identity)?;
    ensure!(
        !state.actionable,
        "M2 future OOS state must be non-actionable"
    );
    let mut candidates = BTreeMap::new();
    for model in &state.identity.models {
        let events = state
            .events
            .iter()
            .filter(|event| event.candidate == model.candidate)
            .collect::<Vec<_>>();
        let mut session_counts = BTreeMap::new();
        let mut volatility_counts = BTreeMap::new();
        for event in &events {
            *session_counts.entry(event.session.clone()).or_insert(0) += 1;
            *volatility_counts
                .entry(event.volatility_regime.clone())
                .or_insert(0) += 1;
        }
        let candidate_report = if events.is_empty() {
            M2FutureCandidateReport {
                candidate: model.candidate,
                readiness: M2FutureReadiness::WaitingFutureSamples,
                events: 0,
                metrics: None,
                fixed_half: None,
                frozen_training_rate: None,
                brier_improvement_ci95: None,
                session_counts,
                volatility_counts,
                blockers: vec![format!(
                    "future_events<{}",
                    state.identity.requirements.min_events
                )],
                actionable: false,
            }
        } else {
            let predictions = events
                .iter()
                .map(|event| {
                    (
                        event.target_settlement_ms,
                        event.up_probability,
                        event.actual_up,
                    )
                })
                .collect::<Vec<_>>();
            let metrics = m2_probability_metrics(
                &predictions,
                state.identity.requirements.high_confidence_threshold,
            )?;
            let fixed_half = baseline_metrics(&events, 0.5);
            let frozen_training_rate = baseline_metrics(&events, model.training_up_rate);
            let interval = bootstrap_brier_improvement_ci(
                &events,
                state.identity.requirements.bootstrap_samples,
                state.identity.requirements.bootstrap_block_events,
                7_341_991_u64.wrapping_add(model.candidate as u64),
            )?;
            let evidence = M2FutureGateEvidence {
                events: events.len(),
                brier: metrics.brier,
                log_loss: metrics.log_loss,
                frozen_baseline_brier: frozen_training_rate.brier,
                frozen_baseline_log_loss: frozen_training_rate.log_loss,
                brier_improvement_ci95: interval,
                calibration_intercept: metrics.calibration_intercept,
                calibration_slope: metrics.calibration_slope,
                high_confidence_events: metrics.high_confidence_events,
                high_confidence_error_rate: metrics.high_confidence_error_rate,
                sessions: session_counts.len(),
                volatility_regimes: volatility_counts.len(),
            };
            let blockers = m2_future_release_blockers(&evidence, &state.identity.requirements);
            let readiness = if blockers.is_empty() {
                M2FutureReadiness::ResearchValidated
            } else if events.len() < state.identity.requirements.min_events {
                M2FutureReadiness::Accumulating
            } else {
                M2FutureReadiness::ResearchRejected
            };
            M2FutureCandidateReport {
                candidate: model.candidate,
                readiness,
                events: events.len(),
                metrics: Some(metrics),
                fixed_half: Some(fixed_half),
                frozen_training_rate: Some(frozen_training_rate),
                brier_improvement_ci95: Some(M2FutureInterval {
                    lower: interval.0,
                    upper: interval.1,
                }),
                session_counts,
                volatility_counts,
                blockers,
                actionable: false,
            }
        };
        candidates.insert(model.candidate.name().to_string(), candidate_report);
    }
    Ok(M2FutureReport {
        schema_version: M2_FUTURE_SCHEMA_VERSION.to_string(),
        identity_sha256: state.identity.identity_sha256.clone(),
        generated_at_ms: Utc::now().timestamp_millis(),
        total_events: state.events.len(),
        independent_events: state
            .events
            .iter()
            .map(|event| event.event_cluster_id.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
        candidates,
        actionable: false,
    })
}

pub fn m2_future_release_blockers(
    evidence: &M2FutureGateEvidence,
    requirements: &M2FutureRequirements,
) -> Vec<String> {
    let mut blockers = Vec::new();
    if evidence.events < requirements.min_events {
        blockers.push(format!("future_events<{}", requirements.min_events));
    }
    if evidence.brier >= 0.25 {
        blockers.push("brier_not_better_than_half".to_string());
    }
    if evidence.log_loss >= std::f64::consts::LN_2 {
        blockers.push("log_loss_not_better_than_half".to_string());
    }
    if evidence.brier >= evidence.frozen_baseline_brier {
        blockers.push("brier_not_better_than_frozen_rate".to_string());
    }
    if evidence.log_loss >= evidence.frozen_baseline_log_loss {
        blockers.push("log_loss_not_better_than_frozen_rate".to_string());
    }
    if evidence.brier_improvement_ci95.0 <= 0.0 {
        blockers.push("brier_improvement_interval_crosses_zero".to_string());
    }
    if evidence.calibration_intercept.abs() > 0.1 {
        blockers.push("calibration_intercept_out_of_range".to_string());
    }
    if !(0.8..=1.2).contains(&evidence.calibration_slope) {
        blockers.push("calibration_slope_out_of_range".to_string());
    }
    if evidence.high_confidence_events < requirements.min_high_confidence_events {
        blockers.push(format!(
            "high_confidence_events<{}",
            requirements.min_high_confidence_events
        ));
    }
    if evidence
        .high_confidence_error_rate
        .is_some_and(|rate| rate > requirements.max_high_confidence_error_rate)
    {
        blockers.push("high_confidence_error_rate_too_high".to_string());
    }
    if evidence.sessions < requirements.min_sessions {
        blockers.push(format!("session_coverage<{}", requirements.min_sessions));
    }
    if evidence.volatility_regimes < requirements.min_volatility_regimes {
        blockers.push(format!(
            "volatility_regime_coverage<{}",
            requirements.min_volatility_regimes
        ));
    }
    blockers
}

fn baseline_metrics(events: &[&M2FutureEvent], probability: f64) -> M2FutureBaselineMetrics {
    let probability = probability.clamp(1e-9, 1.0 - 1e-9);
    let count = events.len() as f64;
    let brier = events
        .iter()
        .map(|event| (probability - f64::from(event.actual_up)).powi(2))
        .sum::<f64>()
        / count;
    let log_loss = events
        .iter()
        .map(|event| {
            if event.actual_up {
                -probability.ln()
            } else {
                -(1.0 - probability).ln()
            }
        })
        .sum::<f64>()
        / count;
    M2FutureBaselineMetrics {
        events: events.len(),
        probability,
        brier,
        log_loss,
    }
}

fn bootstrap_brier_improvement_ci(
    events: &[&M2FutureEvent],
    samples: usize,
    block_events: usize,
    seed: u64,
) -> anyhow::Result<(f64, f64)> {
    ensure!(
        samples >= 20 && block_events > 0,
        "invalid M2 future bootstrap configuration"
    );
    let improvements = events
        .iter()
        .map(|event| 0.25 - (event.up_probability - f64::from(event.actual_up)).powi(2))
        .collect::<Vec<_>>();
    Ok(contiguous_block_mean_ci_xorshift(
        &improvements,
        samples,
        block_events,
        seed,
    ))
}
