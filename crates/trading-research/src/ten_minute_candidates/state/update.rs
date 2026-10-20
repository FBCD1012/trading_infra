use super::*;

pub fn apply_candidate_window(
    state: &mut CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
    input_protocol: &CandidateInputProtocol,
    update: &CandidateWindowUpdate,
) -> anyhow::Result<CandidateUpdateReport> {
    anyhow::ensure!(config.enabled, "ten-minute candidate mining is disabled");
    anyhow::ensure!(
        !config.auto_register_paper && !config.auto_register_live,
        "automatic Paper or Live registration is forbidden"
    );
    anyhow::ensure!(
        update.window_end_ms > update.window_start_ms,
        "candidate window end must be after start"
    );
    anyhow::ensure!(
        update.finalized_at_ms >= update.window_end_ms.saturating_add(SETTLEMENT_DELAY_MS),
        "candidate window cannot finalize before ten-minute markouts are due"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.max_fdr_q),
        "max_fdr_q must be between zero and one"
    );
    anyhow::ensure!(
        config.max_active_contexts_per_family > 0,
        "max active contexts per family must be positive"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.min_window_sample_coverage_ratio),
        "minimum window sample coverage must be between zero and one"
    );
    anyhow::ensure!(
        config.calibration_min_events > 0
            && config.model_validation_min_events > 0
            && config.model_validation_min_actionable_events > 0
            && config.drift_window_count > 0,
        "calibration, validation, and drift event/window counts must be positive"
    );
    anyhow::ensure!(
        (0.0..=1.0).contains(&config.model_validation_max_ece),
        "model validation ECE threshold must be between zero and one"
    );
    anyhow::ensure!(
        config.drift_watch_psi.is_finite()
            && config.drift_block_psi.is_finite()
            && config.drift_watch_psi >= 0.0
            && config.drift_block_psi >= config.drift_watch_psi,
        "drift PSI thresholds must be finite, non-negative, and ordered"
    );
    anyhow::ensure!(
        state.schema_version == CANDIDATE_STATE_SCHEMA_VERSION,
        "unsupported ten-minute candidate state schema `{}`",
        state.schema_version
    );
    let protocol_hash = candidate_protocol_hash(config, input_protocol);
    let governance_policy_hash = candidate_governance_policy_hash(config);
    if state.feature_version.is_empty() {
        state.feature_version = config.feature_version.clone();
    }
    if state.protocol_hash.is_empty() {
        state.protocol_hash = protocol_hash.clone();
    }
    if state.governance_policy_hash.is_empty() {
        state.governance_policy_hash = governance_policy_hash.clone();
    }
    anyhow::ensure!(
        state.feature_version == config.feature_version,
        "candidate feature version changed from `{}` to `{}`",
        state.feature_version,
        config.feature_version
    );
    if state.protocol_hash != protocol_hash {
        anyhow::ensure!(
            state.processed_windows.is_empty()
                && state.consumed_event_cluster_ids.is_empty()
                && state.calibration_observations.is_empty()
                && state.discoveries.is_empty()
                && state.candidates.is_empty()
                && state.bins.is_none()
                && state.fair_model.is_none(),
            "candidate statistical protocol changed after data collection; use a new state path"
        );
        state.protocol_hash = protocol_hash.clone();
    }
    if state.governance_policy_hash != governance_policy_hash {
        anyhow::ensure!(
            state.bins.is_none()
                && state.fair_model.is_none()
                && state.model_validation.samples.is_empty()
                && state.drift == DriftAssessment::default()
                && state.discoveries.is_empty()
                && state.candidates.is_empty(),
            "candidate governance protocol changed after evidence was frozen; rebuild governance state from the raw sample CSV"
        );
        state.governance_policy_hash = governance_policy_hash;
    }
    if let Some(processed) = state.processed_windows.get(&update.window_id) {
        anyhow::ensure!(
            processed.window_start_ms == update.window_start_ms
                && processed.window_end_ms == update.window_end_ms,
            "processed candidate window changed boundaries"
        );
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: true,
            bins_frozen: false,
            calibration_events: state.bins.as_ref().map_or_else(
                || calibration_event_count(&state.calibration_observations),
                |bins| bins.calibration_events,
            ),
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if state.processed_windows.values().any(|processed| {
        processed.window_start_ms == update.window_start_ms
            && processed.window_end_ms == update.window_end_ms
    }) {
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: true,
            bins_frozen: false,
            calibration_events: state.bins.as_ref().map_or_else(
                || calibration_event_count(&state.calibration_observations),
                |bins| bins.calibration_events,
            ),
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if let Some(latest_end_ms) = state
        .processed_windows
        .values()
        .map(|processed| processed.window_end_ms)
        .max()
    {
        anyhow::ensure!(
            update.window_start_ms >= latest_end_ms,
            "candidate windows must advance strictly after the last processed window"
        );
    }
    anyhow::ensure!(
        update.observations.iter().all(|observation| {
            observation.sample_time_ms >= update.window_start_ms
                && observation.sample_time_ms < update.window_end_ms
                && observation.target_markout_ms > observation.sample_time_ms
                && observation.target_markout_ms <= update.finalized_at_ms
        }),
        "candidate observations fall outside the finalized window"
    );
    let incoming_event_clusters = update
        .observations
        .iter()
        .map(|observation| observation.event_cluster_id.as_str())
        .collect::<BTreeSet<_>>();
    anyhow::ensure!(
        incoming_event_clusters
            .iter()
            .all(|event_cluster_id| !state.consumed_event_cluster_ids.contains(*event_cluster_id)),
        "candidate event cluster was already consumed by an earlier window"
    );
    let (observed_samples, expected_samples) = sample_opportunity_coverage(update, input_protocol)?;
    let coverage = observed_samples as f64 / expected_samples as f64;
    anyhow::ensure!(
        coverage >= config.min_window_sample_coverage_ratio,
        "candidate window sample coverage is incomplete: samples={} expected={} ratio={:.3}",
        observed_samples,
        expected_samples,
        coverage
    );

    if state.bins.is_none() {
        merge_calibration_observations(&mut state.calibration_observations, &update.observations);
        let readiness = evaluate_calibration_readiness(
            &state.calibration_observations,
            calibration_requirements(config),
        );
        let mut bins = (readiness.status == CalibrationStatus::ReadyToFreeze)
            .then(|| {
                calibrate_observation_bins(
                    &state.calibration_observations,
                    config.calibration_min_events,
                    &config.feature_version,
                )
            })
            .flatten();
        let mut fair_model = None;
        if bins.is_some() && config.calibration_min_events >= 10 {
            let training_rows = state
                .calibration_observations
                .iter()
                .map(training_row_from_observation)
                .collect::<Vec<_>>();
            let min_fold_training_events = (config.calibration_min_events / 3).max(1);
            match train_fair_model(
                &training_rows,
                &protocol_hash,
                &GamTrainingConfig {
                    min_training_events: config.calibration_min_events,
                    min_fold_training_events,
                    ..GamTrainingConfig::default()
                },
            ) {
                Ok(model) => {
                    fair_model = Some(model);
                    state.fair_model_training_error = None;
                }
                Err(error) => {
                    state.fair_model_training_error = Some(format!("{error:#}"));
                    bins = None;
                }
            }
        }
        let bins_frozen = bins.is_some();
        let calibration_events = bins.as_ref().map_or_else(
            || calibration_event_count(&state.calibration_observations),
            |bins| bins.calibration_events,
        );
        if let Some(bins) = bins {
            state.bins = Some(bins);
            state.fair_model = fair_model;
            state.model_validation = FairModelValidationState::default();
            state.drift = DriftAssessment::default();
            state.calibration_observations.clear();
            state.fair_model_training_error = None;
        }
        let calibration_readiness = calibration_readiness_for_state(state, config);
        record_processed_window(state, update);
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: false,
            bins_frozen,
            calibration_events,
            calibration_readiness,
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }

    let bins = state.bins.clone().context("candidate bins missing")?;
    let drift_window = build_drift_window_summary(&update.window_id, &bins, &update.observations);
    state.drift = update_drift_status(
        &state.drift.recent_windows,
        drift_window,
        config.drift_window_count,
        config.drift_watch_psi,
        config.drift_block_psi,
    );
    if state.drift.status == DriftStatus::Drifted {
        if let Some(model) = state.fair_model.as_mut() {
            model.shadow_actionable = false;
        }
        record_processed_window(state, update);
        return Ok(CandidateUpdateReport {
            window_id: update.window_id.clone(),
            duplicate_window: false,
            bins_frozen: false,
            calibration_events: bins.calibration_events,
            calibration_readiness: calibration_readiness_for_state(state, config),
            fair_model_version: state
                .fair_model
                .as_ref()
                .map(|model| model.model_version.clone()),
            fair_model_training_error: state.fair_model_training_error.clone(),
            model_validation: model_validation_summary_for_state(state, config),
            drift: state.drift.clone(),
            tested_candidates: 0,
            newly_frozen: Vec::new(),
            candidate_count: state.candidates.len(),
        });
    }
    if let Some(model) = state.fair_model.as_mut() {
        observe_future_model_validation(model, &mut state.model_validation, &update.observations)?;
        let validation = evaluate_model_validation(
            &state.model_validation,
            config.model_validation_min_events,
            config.model_validation_min_actionable_events,
            config.model_validation_max_ece,
            state.drift.status,
        );
        model.actionable_sample_minutes = validation.actionable_sample_minutes.clone();
        model.shadow_actionable = validation.shadow_actionable;
    }
    let metrics = build_candidate_window_metrics(
        &update.observations,
        &bins,
        &protocol_hash,
        CandidateWindowConfig {
            max_interaction_order: config.max_interaction_order,
            max_candidates: config.max_candidates_per_window,
            min_samples: 1,
        },
        update.window_start_ms,
        update.window_end_ms,
    )?;

    for metric in &metrics {
        if metric.samples < config.min_samples_per_window {
            continue;
        }
        let condition_hash = metric.signature.condition_hash();
        state
            .discoveries
            .entry(condition_hash.clone())
            .or_insert_with(|| CandidateDiscoveryState {
                condition_hash,
                signature: metric.signature.clone(),
                aggregate: CandidateEvidenceAggregate::default(),
            })
            .aggregate
            .observe(Some(metric), config.max_fdr_q);
    }

    for candidate in state.candidates.values_mut() {
        let metric = metrics
            .iter()
            .find(|metric| metric.signature.condition_hash() == candidate.condition_hash);
        candidate.validation.observe(metric, config.max_fdr_q);
        if candidate.status != CandidateValidationStatus::RejectedByEvidence {
            candidate.status = if rejection_pass(&candidate.validation, &config.rejection) {
                CandidateValidationStatus::RejectedByEvidence
            } else if thresholds_pass(&candidate.validation, &config.review) {
                CandidateValidationStatus::QualifiedForReview
            } else {
                CandidateValidationStatus::FrozenValidating
            };
        }
    }

    let frozen_hashes = state
        .candidates
        .values()
        .map(|candidate| candidate.condition_hash.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let active_candidates = state
        .candidates
        .values()
        .filter(|candidate| candidate.status != CandidateValidationStatus::RejectedByEvidence)
        .count();
    let available_slots = config
        .max_active_candidates
        .saturating_sub(active_candidates);
    let mut nominations = state
        .discoveries
        .values()
        .filter(|discovery| !frozen_hashes.contains(discovery.condition_hash.as_str()))
        .filter(|discovery| thresholds_pass(&discovery.aggregate, &config.nomination))
        .cloned()
        .collect::<Vec<_>>();
    nominations.sort_by(|left, right| {
        right
            .aggregate
            .regime_edge_ci_lower_r
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(
                &left
                    .aggregate
                    .regime_edge_ci_lower_r
                    .unwrap_or(f64::NEG_INFINITY),
            )
            .then_with(|| {
                right
                    .aggregate
                    .edge_vs_regime_r()
                    .total_cmp(&left.aggregate.edge_vs_regime_r())
            })
            .then_with(|| {
                right
                    .aggregate
                    .fdr_pass_window_ratio()
                    .total_cmp(&left.aggregate.fdr_pass_window_ratio())
            })
            .then_with(|| right.aggregate.samples.cmp(&left.aggregate.samples))
            .then_with(|| left.condition_hash.cmp(&right.condition_hash))
    });

    let mut family_counts = BTreeMap::<String, usize>::new();
    for candidate in state
        .candidates
        .values()
        .filter(|candidate| candidate.status != CandidateValidationStatus::RejectedByEvidence)
    {
        *family_counts
            .entry(candidate.signature.family_hash())
            .or_default() += 1;
    }
    let mut newly_frozen = Vec::new();
    for discovery in nominations {
        if newly_frozen.len() >= available_slots {
            break;
        }
        let family_hash = discovery.signature.family_hash();
        let family_count = family_counts.entry(family_hash).or_default();
        if *family_count >= config.max_active_contexts_per_family {
            continue;
        }
        *family_count += 1;
        let id = format!(
            "TMP-AUTO-{}",
            discovery.condition_hash[..12].to_ascii_uppercase()
        );
        state.candidates.insert(
            id.clone(),
            FrozenTenMinuteCandidate {
                id: id.clone(),
                condition_hash: discovery.condition_hash,
                signature: discovery.signature,
                frozen_at_ms: update.window_end_ms,
                status: CandidateValidationStatus::FrozenValidating,
                discovery_at_freeze: discovery.aggregate,
                validation: CandidateEvidenceAggregate::default(),
            },
        );
        newly_frozen.push(id);
    }

    record_processed_window(state, update);
    Ok(CandidateUpdateReport {
        window_id: update.window_id.clone(),
        duplicate_window: false,
        bins_frozen: false,
        calibration_events: bins.calibration_events,
        calibration_readiness: calibration_readiness_for_state(state, config),
        fair_model_version: state
            .fair_model
            .as_ref()
            .map(|model| model.model_version.clone()),
        fair_model_training_error: state.fair_model_training_error.clone(),
        model_validation: model_validation_summary_for_state(state, config),
        drift: state.drift.clone(),
        tested_candidates: metrics.len(),
        newly_frozen,
        candidate_count: state.candidates.len(),
    })
}

pub(super) fn merge_calibration_observations(
    current: &mut Vec<CandidateObservation>,
    incoming: &[CandidateObservation],
) {
    let mut by_sample = current
        .drain(..)
        .map(|observation| (observation.sample_id.clone(), observation))
        .collect::<BTreeMap<_, _>>();
    for observation in incoming {
        by_sample
            .entry(observation.sample_id.clone())
            .or_insert_with(|| observation.clone());
    }
    *current = by_sample.into_values().collect();
}

pub(super) fn calibration_event_count(observations: &[CandidateObservation]) -> usize {
    observations
        .iter()
        .map(|observation| observation.event_cluster_id.as_str())
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

pub(super) fn calibration_requirements(
    config: &TenMinuteCandidateMiningConfig,
) -> CalibrationRequirements {
    CalibrationRequirements {
        min_events: config.calibration_min_events,
        min_span_hours: config.calibration_min_span_hours,
        min_events_per_session: config.calibration_min_events_per_session,
    }
}

pub(super) fn calibration_readiness_for_state(
    state: &CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
) -> CalibrationReadiness {
    if let Some(bins) = &state.bins {
        return CalibrationReadiness {
            status: CalibrationStatus::Frozen,
            distinct_events: bins.profile.distinct_events,
            span_hours: bins
                .profile
                .last_event_ms
                .saturating_sub(bins.profile.first_event_ms) as f64
                / 3_600_000.0,
            session_events: bins.profile.session_events.clone(),
            blockers: Vec::new(),
        };
    }
    evaluate_calibration_readiness(
        &state.calibration_observations,
        calibration_requirements(config),
    )
}

pub(super) fn model_validation_summary_for_state(
    state: &CandidateMiningState,
    config: &TenMinuteCandidateMiningConfig,
) -> Option<FairModelValidationSummary> {
    state.fair_model.as_ref().map(|_| {
        evaluate_model_validation(
            &state.model_validation,
            config.model_validation_min_events,
            config.model_validation_min_actionable_events,
            config.model_validation_max_ece,
            state.drift.status,
        )
    })
}

pub(super) fn sample_opportunity_coverage(
    update: &CandidateWindowUpdate,
    input_protocol: &CandidateInputProtocol,
) -> anyhow::Result<(usize, usize)> {
    let sample_minutes = input_protocol
        .sample_minutes
        .iter()
        .copied()
        .collect::<BTreeSet<_>>();
    anyhow::ensure!(
        !sample_minutes.is_empty()
            && sample_minutes.len() == input_protocol.sample_minutes.len()
            && sample_minutes.iter().all(|minute| *minute <= 9),
        "candidate input sample minutes must be unique values from zero through nine"
    );
    anyhow::ensure!(
        input_protocol.max_markout_lag_ms >= 0,
        "candidate input markout lag must be non-negative"
    );

    let mut expected = BTreeSet::new();
    let mut event_start_ms =
        update.window_start_ms.div_euclid(SETTLEMENT_DELAY_MS) * SETTLEMENT_DELAY_MS;
    while event_start_ms < update.window_end_ms {
        let target_markout_ms = event_start_ms.saturating_add(SETTLEMENT_DELAY_MS);
        for minute in &sample_minutes {
            let sample_time_ms = event_start_ms.saturating_add(i64::from(*minute) * 60_000);
            if sample_time_ms >= update.window_start_ms && sample_time_ms < update.window_end_ms {
                expected.insert((target_markout_ms, *minute));
            }
        }
        event_start_ms = event_start_ms.saturating_add(SETTLEMENT_DELAY_MS);
    }
    anyhow::ensure!(
        !expected.is_empty(),
        "candidate window contains no expected sample opportunities"
    );

    let mut observed = BTreeSet::new();
    for observation in &update.observations {
        let minute = match observation.values.get(&CandidateFeature::SampleMinute) {
            Some(FeatureValue::Category(value)) => value
                .strip_prefix('M')
                .and_then(|value| value.parse::<u32>().ok()),
            _ => None,
        }
        .context("candidate observation is missing a valid sample minute")?;
        anyhow::ensure!(
            sample_minutes.contains(&minute),
            "candidate observation uses sample minute M{minute} outside the input protocol"
        );
        let key = (observation.target_markout_ms, minute);
        if expected.contains(&key) {
            observed.insert(key);
        }
    }
    Ok((observed.len(), expected.len()))
}

pub(super) fn record_processed_window(
    state: &mut CandidateMiningState,
    update: &CandidateWindowUpdate,
) {
    state.consumed_event_cluster_ids.extend(
        update
            .observations
            .iter()
            .map(|observation| observation.event_cluster_id.clone()),
    );
    state.processed_windows.insert(
        update.window_id.clone(),
        ProcessedCandidateWindow {
            window_start_ms: update.window_start_ms,
            window_end_ms: update.window_end_ms,
            finalized_at_ms: update.finalized_at_ms,
        },
    );
    state.updated_at_ms = update.finalized_at_ms;
}

pub(super) fn thresholds_pass(
    aggregate: &CandidateEvidenceAggregate,
    thresholds: &TenMinuteCandidateThresholdConfig,
) -> bool {
    aggregate.active_windows >= thresholds.min_windows
        && aggregate.phase_edge_active_windows >= thresholds.min_windows
        && aggregate.regime_edge_active_windows >= thresholds.min_windows
        && aggregate.distinct_10m_blocks >= thresholds.min_blocks
        && aggregate.samples >= thresholds.min_samples
        && aggregate.positive_ev_window_ratio() >= thresholds.min_positive_ev_window_ratio
        && aggregate.positive_phase_edge_window_ratio() >= thresholds.min_positive_edge_window_ratio
        && aggregate.positive_regime_edge_window_ratio()
            >= thresholds.min_positive_edge_window_ratio
        && aggregate.fdr_pass_window_ratio() >= thresholds.min_fdr_pass_window_ratio
        && aggregate.condition_ev_r() > thresholds.min_condition_ev_r
        && aggregate.edge_vs_phase_r() > 0.0
        && aggregate.edge_vs_regime_r() > thresholds.min_edge_vs_baseline_r
        && (!thresholds.require_positive_ci_lower
            || (aggregate
                .condition_ev_ci_lower_r
                .is_some_and(|value| value > 0.0)
                && aggregate
                    .regime_edge_ci_lower_r
                    .is_some_and(|value| value > 0.0)))
}

pub(super) fn rejection_pass(
    aggregate: &CandidateEvidenceAggregate,
    rejection: &TenMinuteCandidateRejectionConfig,
) -> bool {
    rejection.enabled
        && aggregate.observed_windows >= rejection.min_observed_windows
        && aggregate.active_windows > 0
        && (aggregate
            .regime_edge_ci_upper_r
            .is_some_and(|value| value <= rejection.max_edge_ci_upper_r)
            || (aggregate.edge_vs_regime_r() <= rejection.max_edge_vs_baseline_r
                && aggregate.positive_regime_edge_window_ratio()
                    <= rejection.max_positive_edge_window_ratio))
}

pub(super) fn weighted_mean(sum: f64, count: usize) -> f64 {
    if count == 0 {
        0.0
    } else {
        sum / count as f64
    }
}
