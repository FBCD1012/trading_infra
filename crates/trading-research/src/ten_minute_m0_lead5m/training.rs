use super::*;

pub fn train_and_publish_lead5m(
    lead5m_dataset_dir: &Path,
    core_dataset_dir: &Path,
    internal_model: &FrozenM0ProbabilityModelV1,
    model_path: &Path,
    audit_path: &Path,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<Lead5mTrainingResultV1> {
    train_and_publish_lead5m_with_optional_internal(
        lead5m_dataset_dir,
        core_dataset_dir,
        Some(internal_model),
        model_path,
        audit_path,
        config,
    )
}

pub fn train_and_publish_lead5m_with_optional_internal(
    lead5m_dataset_dir: &Path,
    core_dataset_dir: &Path,
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    model_path: &Path,
    audit_path: &Path,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<Lead5mTrainingResultV1> {
    ensure!(
        model_path != audit_path,
        "Lead5m model and audit paths must be different"
    );
    validate_lead5m_training_config(config)?;
    if let Some(internal_model) = internal_model {
        validate_m0_model(internal_model)?;
        ensure!(
            internal_model.model_kind == M0ModelKind::Internal,
            "Lead5m benchmark model must be Internal"
        );
    }

    let dataset = load_verified_lead5m_dataset(lead5m_dataset_dir)?;
    let core = load_verified_m0_dataset(core_dataset_dir)?;
    let core_csv_sha256 = core
        .manifest
        .files_sha256
        .get("core.csv")
        .context("canonical M0 manifest has no core.csv hash")?;
    ensure!(
        dataset.manifest.core_dataset_id == core.manifest.dataset_id
            && dataset.manifest.core_csv_sha256 == *core_csv_sha256,
        "Lead5m dataset does not reference the supplied canonical core"
    );

    let core_by_event = core
        .core
        .iter()
        .map(|row| (row.event_cluster_id.as_str(), row))
        .collect::<BTreeMap<_, _>>();
    let mut rows_by_event = BTreeMap::new();
    let mut internal_by_event = BTreeMap::new();
    let mut training = Vec::new();
    let mut selection = Vec::new();
    let mut holdout = Vec::new();
    for row in &dataset.rows {
        let core_row = core_by_event
            .get(row.event_cluster_id.as_str())
            .with_context(|| format!("missing canonical core event {}", row.event_cluster_id))?;
        ensure!(
            core_row.sample_id == row.core_sample_id
                && core_row.sample_time_ms == row.core_sample_time_ms
                && core_row.target_ms == row.target_ms
                && core_row.actual_up == row.actual_up,
            "Lead5m/core identity mismatch for {}",
            row.event_cluster_id
        );
        let internal = build_m0_internal_input(&core_row.feature_context)?;
        let training_row = M0TrainingRow {
            event_cluster_id: row.event_cluster_id.clone(),
            sample_time_ms: row.core_sample_time_ms,
            target_ms: row.target_ms,
            sample_minute: 0,
            internal: internal.clone(),
            poly: None,
            lead5m: Some(M0Lead5mInput {
                internal: internal.clone(),
                active_leg_up_probability: row.active_leg_up_probability,
                probability_change_10s: row.probability_change_10s,
                probability_change_30s: row.probability_change_30s,
                spread: row.active_leg_spread,
                quote_age_ms: row.active_leg_quote_age_ms,
                max_quote_age_ms: dataset.manifest.build_config.max_quote_age_ms,
            }),
            raw_structural_up_probability: row.raw_structural_up_probability,
            actual_up: row.actual_up,
            flat: false,
        };
        rows_by_event.insert(row.event_cluster_id.as_str(), row);
        internal_by_event.insert(row.event_cluster_id.as_str(), internal.clone());
        match row.cohort {
            Lead5mCohortV1::Training => training.push(training_row),
            Lead5mCohortV1::Selection => selection.push(training_row),
            Lead5mCohortV1::HistoricalHoldout => holdout.push(training_row),
        }
    }

    let protocol_hash = lead5m_training_protocol_hash(&dataset.manifest, config)?;
    let mut coverage_blockers = Vec::new();
    if training.len() < config.m0.min_training_events {
        coverage_blockers.push(format!("training_events<{}", config.m0.min_training_events));
    }
    if selection.len() < config.m0.min_calibration_events {
        coverage_blockers.push(format!(
            "selection_events<{}",
            config.m0.min_calibration_events
        ));
    }
    if holdout.len() < config.m0.min_sealed_oos_events {
        coverage_blockers.push(format!(
            "historical_holdout_events<{}",
            config.m0.min_sealed_oos_events
        ));
    }
    if !coverage_blockers.is_empty() {
        let constant_probability = training_rate(&training);
        let selection_benchmarks = available_baseline_benchmarks(
            &selection,
            internal_model,
            constant_probability,
            &mut coverage_blockers,
        );
        let holdout_benchmarks = available_baseline_benchmarks(
            &holdout,
            internal_model,
            constant_probability,
            &mut coverage_blockers,
        );
        coverage_blockers.sort();
        coverage_blockers.dedup();
        let audit = Lead5mTrainingAuditV1 {
            schema_version: "ten_minute_m0_lead5m_training_audit.v1".into(),
            dataset_id: dataset.manifest.dataset_id.clone(),
            core_dataset_id: core.manifest.dataset_id.clone(),
            core_csv_sha256: core_csv_sha256.clone(),
            protocol_hash,
            canonical_cohort_counts: dataset.audit.cohort_core_counts.clone(),
            admitted_cohort_counts: dataset.audit.cohort_admitted_counts.clone(),
            paired_selection_events: 0,
            paired_historical_holdout_events: 0,
            candidate_audits: Vec::new(),
            selection_benchmarks,
            historical_holdout_benchmarks: holdout_benchmarks,
            probability_quality: M0MetricSummary::default(),
            blockers: coverage_blockers,
            selected_model_version: None,
            promoted: false,
        };
        trading_infra::storage::atomic_json::write_pretty_durable(audit_path, &audit)
            .with_context(|| format!("failed to persist Lead5m audit {}", audit_path.display()))?;
        return Ok(Lead5mTrainingResultV1 { model: None, audit });
    }
    let fixed = train_m0_fixed_channel(
        M0ModelKind::Lead5mChallenger,
        &training,
        &selection,
        &holdout,
        &protocol_hash,
        &config.m0,
        &core.eligible_internal_features,
    )?;
    let mut blockers = Vec::new();
    let mut selection_benchmarks = BTreeMap::new();
    let mut holdout_benchmarks = BTreeMap::new();
    let mut probability_quality = M0MetricSummary::default();
    let mut paired_selection_events = 0;
    let mut paired_historical_holdout_events = 0;

    if fixed.model.is_some() {
        let selection_comparison = paired_benchmarks(
            &fixed.selection,
            &rows_by_event,
            &internal_by_event,
            internal_model,
            training_rate(&training),
            &mut blockers,
        );
        paired_selection_events = selection_comparison.paired_events;
        selection_benchmarks = selection_comparison.benchmarks;
        let paired_scored = selection_comparison.lead_events;
        let (quality, quality_blockers) =
            evaluate_m0_probability_quality(&paired_scored, &config.quality);
        probability_quality = quality;
        blockers.extend(quality_blockers);
        apply_benchmark_gates(&selection_benchmarks, config, &mut blockers);

        let holdout_comparison = paired_benchmarks(
            &fixed.historical_holdout,
            &rows_by_event,
            &internal_by_event,
            internal_model,
            training_rate(&training),
            &mut blockers,
        );
        paired_historical_holdout_events = holdout_comparison.paired_events;
        holdout_benchmarks = holdout_comparison.benchmarks;
    } else {
        blockers.push("no_lead5m_candidate".to_string());
    }
    blockers.sort();
    blockers.dedup();

    let promoted = fixed.model.is_some() && blockers.is_empty();
    let model = promoted.then(|| fixed.model.clone().expect("checked model"));
    let audit = Lead5mTrainingAuditV1 {
        schema_version: "ten_minute_m0_lead5m_training_audit.v1".into(),
        dataset_id: dataset.manifest.dataset_id.clone(),
        core_dataset_id: core.manifest.dataset_id.clone(),
        core_csv_sha256: core_csv_sha256.clone(),
        protocol_hash: protocol_hash.clone(),
        canonical_cohort_counts: dataset.audit.cohort_core_counts.clone(),
        admitted_cohort_counts: dataset.audit.cohort_admitted_counts.clone(),
        paired_selection_events,
        paired_historical_holdout_events,
        candidate_audits: fixed.audits,
        selection_benchmarks,
        historical_holdout_benchmarks: holdout_benchmarks,
        probability_quality,
        blockers,
        selected_model_version: model.as_ref().map(|model| model.model_version.clone()),
        promoted,
    };

    trading_infra::storage::atomic_json::write_pretty_durable(audit_path, &audit)
        .with_context(|| format!("failed to persist Lead5m audit {}", audit_path.display()))?;
    if let Some(model) = &model {
        persist_m0_model_atomic(
            model_path,
            model,
            M0ModelKind::Lead5mChallenger,
            &protocol_hash,
        )?;
    }
    Ok(Lead5mTrainingResultV1 { model, audit })
}

fn available_baseline_benchmarks(
    rows: &[M0TrainingRow],
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    constant_probability: f64,
    blockers: &mut Vec<String>,
) -> BTreeMap<String, Lead5mBenchmarkMetricsV1> {
    let mut benchmarks = BTreeMap::new();
    let outcomes = |probability: &dyn Fn(&M0TrainingRow) -> f64| {
        rows.iter()
            .map(|row| (probability(row), row.actual_up))
            .collect::<Vec<_>>()
    };
    benchmarks.insert(
        "brier_0_25".to_string(),
        benchmark_metrics(&outcomes(&|_| 0.5)),
    );
    benchmarks.insert(
        "training_rate_constant".to_string(),
        benchmark_metrics(&outcomes(&|_| constant_probability)),
    );
    benchmarks.insert(
        "raw_structural".to_string(),
        benchmark_metrics(&outcomes(&|row| row.raw_structural_up_probability)),
    );
    benchmarks.insert(
        "active_quote".to_string(),
        benchmark_metrics(&outcomes(&|row| {
            row.lead5m
                .as_ref()
                .expect("validated Lead5m row")
                .active_leg_up_probability
        })),
    );
    let Some(internal_model) = internal_model else {
        blockers.push("paired_internal_model_unavailable".to_string());
        return benchmarks;
    };
    let internal = rows
        .iter()
        .map(|row| {
            predict_m0_probability(
                internal_model,
                M0ProbabilityInput::Internal(&row.internal),
                row.sample_time_ms,
            )
            .map(|prediction| (prediction.up_probability, row.actual_up))
        })
        .collect::<anyhow::Result<Vec<_>>>();
    match internal {
        Ok(values) => {
            benchmarks.insert("selected_internal".to_string(), benchmark_metrics(&values));
        }
        Err(_) => blockers.push("paired_internal_model_unavailable".to_string()),
    }
    benchmarks
}

#[derive(Debug)]
struct PairedBenchmarks {
    paired_events: usize,
    benchmarks: BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    lead_events: Vec<M0ScoredEvent>,
}

fn paired_benchmarks(
    lead_events: &[M0ScoredEvent],
    rows_by_event: &BTreeMap<&str, &Lead5mDatasetRowV1>,
    internal_by_event: &BTreeMap<&str, trading_core::ten_minute_m0_probability::M0InternalInput>,
    internal_model: Option<&FrozenM0ProbabilityModelV1>,
    constant_probability: f64,
    blockers: &mut Vec<String>,
) -> PairedBenchmarks {
    let mut paired = Vec::new();
    let mut missing_internal = 0;
    for lead in lead_events {
        let Some(source) = rows_by_event.get(lead.event_cluster_id.as_str()) else {
            missing_internal += 1;
            continue;
        };
        let Some(internal_model) = internal_model else {
            missing_internal += 1;
            continue;
        };
        let internal_input = match internal_by_event
            .get(lead.event_cluster_id.as_str())
            .context("canonical Internal input unavailable")
            .and_then(|input| {
                predict_m0_probability(
                    internal_model,
                    M0ProbabilityInput::Internal(input),
                    input.generated_at_ms,
                )
                .map(|prediction| prediction.up_probability)
            }) {
            Ok(probability) => probability,
            Err(_) => {
                missing_internal += 1;
                continue;
            }
        };
        paired.push((lead.clone(), *source, internal_input));
    }
    if missing_internal > 0 || paired.is_empty() {
        blockers.push("paired_internal_model_unavailable".to_string());
    }
    let mut benchmarks = BTreeMap::new();
    let probabilities = |select: &dyn Fn(&M0ScoredEvent, &Lead5mDatasetRowV1, f64) -> f64| {
        paired
            .iter()
            .map(|(lead, source, internal)| (select(lead, source, *internal), lead.actual_up))
            .collect::<Vec<_>>()
    };
    benchmarks.insert(
        "brier_0_25".to_string(),
        benchmark_metrics(&probabilities(&|_, _, _| 0.5)),
    );
    benchmarks.insert(
        "training_rate_constant".to_string(),
        benchmark_metrics(&probabilities(&|_, _, _| constant_probability)),
    );
    benchmarks.insert(
        "raw_structural".to_string(),
        benchmark_metrics(&probabilities(&|lead, _, _| {
            lead.raw_structural_up_probability
        })),
    );
    benchmarks.insert(
        "active_quote".to_string(),
        benchmark_metrics(&probabilities(&|_, source, _| {
            source.active_leg_up_probability
        })),
    );
    benchmarks.insert(
        "selected_internal".to_string(),
        benchmark_metrics(&probabilities(&|_, _, internal| internal)),
    );
    benchmarks.insert(
        "lead5m".to_string(),
        benchmark_metrics(&probabilities(&|lead, _, _| lead.probability)),
    );
    PairedBenchmarks {
        paired_events: paired.len(),
        benchmarks,
        lead_events: paired.into_iter().map(|(lead, _, _)| lead).collect(),
    }
}

fn benchmark_metrics(values: &[(f64, f64)]) -> Lead5mBenchmarkMetricsV1 {
    if values.is_empty() {
        return Lead5mBenchmarkMetricsV1::default();
    }
    let count = values.len() as f64;
    let high_confidence = values
        .iter()
        .filter(|(probability, _)| *probability >= 0.65 || *probability <= 0.35)
        .collect::<Vec<_>>();
    let high_confidence_wrong_rate = (!high_confidence.is_empty()).then(|| {
        high_confidence
            .iter()
            .filter(|(probability, actual)| (*probability >= 0.5) != (*actual >= 0.5))
            .count() as f64
            / high_confidence.len() as f64
    });
    Lead5mBenchmarkMetricsV1 {
        events: values.len(),
        brier: values
            .iter()
            .map(|(probability, actual)| (probability - actual).powi(2))
            .sum::<f64>()
            / count,
        log_loss: values
            .iter()
            .map(|(probability, actual)| {
                let probability = probability.clamp(1e-9, 1.0 - 1e-9);
                -(actual * probability.ln() + (1.0 - actual) * (1.0 - probability).ln())
            })
            .sum::<f64>()
            / count,
        auc: optional_binary_auc(values),
        high_confidence_events: high_confidence.len(),
        high_confidence_wrong_rate,
    }
}

fn apply_benchmark_gates(
    benchmarks: &BTreeMap<String, Lead5mBenchmarkMetricsV1>,
    config: &Lead5mTrainingConfigV1,
    blockers: &mut Vec<String>,
) {
    let Some(lead) = benchmarks
        .get("lead5m")
        .filter(|metrics| metrics.events > 0)
    else {
        blockers.push("lead5m_selection_metrics_unavailable".to_string());
        return;
    };
    for name in [
        "brier_0_25",
        "training_rate_constant",
        "raw_structural",
        "active_quote",
        "selected_internal",
    ] {
        let Some(benchmark) = benchmarks
            .get(name)
            .filter(|metrics| metrics.events == lead.events)
        else {
            blockers.push(format!("paired_{name}_unavailable"));
            continue;
        };
        if lead.brier + config.min_brier_improvement >= benchmark.brier {
            blockers.push(format!("brier_not_better_than_{name}"));
        }
        if lead.log_loss + config.min_log_loss_improvement >= benchmark.log_loss {
            blockers.push(format!("log_loss_not_better_than_{name}"));
        }
    }
}

fn training_rate(rows: &[M0TrainingRow]) -> f64 {
    (rows.iter().map(|row| row.actual_up).sum::<f64>() / rows.len().max(1) as f64)
        .clamp(1e-9, 1.0 - 1e-9)
}

fn validate_lead5m_training_config(config: &Lead5mTrainingConfigV1) -> anyhow::Result<()> {
    ensure!(
        config.min_brier_improvement.is_finite()
            && config.min_brier_improvement >= 0.0
            && config.min_log_loss_improvement.is_finite()
            && config.min_log_loss_improvement >= 0.0,
        "invalid Lead5m benchmark improvement tolerance"
    );
    Ok(())
}

fn lead5m_training_protocol_hash(
    manifest: &Lead5mDatasetManifestV1,
    config: &Lead5mTrainingConfigV1,
) -> anyhow::Result<String> {
    let optimizer = &config.m0.optimizer;
    let identity = serde_json::to_vec(&(
        "ten_minute_m0_lead5m_training.v1",
        &manifest.dataset_id,
        &manifest.core_dataset_id,
        &manifest.core_csv_sha256,
        &manifest.poly_source_sha256,
        (
            config.m0.train_fraction.to_bits(),
            config.m0.calibration_fraction.to_bits(),
            config.m0.min_training_events,
            config.m0.min_calibration_events,
            config.m0.min_sealed_oos_events,
            optimizer.min_training_events,
            optimizer.oof_folds,
            optimizer.min_fold_training_events,
            optimizer.max_iterations,
            optimizer.learning_rate.to_bits(),
            optimizer.l2_penalty.to_bits(),
            optimizer.convergence_tolerance.to_bits(),
        ),
        (
            config.min_brier_improvement.to_bits(),
            config.min_log_loss_improvement.to_bits(),
        ),
        &config.quality,
    ))?;
    Ok(sha256_prefixed(&identity))
}

pub(super) fn reconcile_candidate(
    core: &M0CoreRowV1,
    candidate: &PolyTwoLegReportRow,
    cutoff_ms: i64,
    config: &Lead5mDatasetBuildConfigV1,
) -> Result<(), Lead5mRejectionReasonV1> {
    if candidate.settlement_price_source != "AggTradeLast"
        || candidate.settlement_price_protocol != SETTLEMENT_PRICE_PROTOCOL
    {
        return Err(Lead5mRejectionReasonV1::ProtocolMismatch);
    }
    if candidate.window_start_ms != core.window_start_ms {
        return Err(Lead5mRejectionReasonV1::TargetMismatch);
    }
    if !candidate.timely {
        return Err(Lead5mRejectionReasonV1::Untimely);
    }
    if !matches!(candidate.outcome.as_str(), "WIN" | "LOSS")
        || (candidate.outcome == "WIN") != candidate.up_win
    {
        return Err(Lead5mRejectionReasonV1::Unresolved);
    }
    if candidate.target_markout_ms != core.target_ms {
        return Err(Lead5mRejectionReasonV1::TargetMismatch);
    }
    if f64::from(candidate.up_win) != core.actual_up {
        return Err(Lead5mRejectionReasonV1::OutcomeMismatch);
    }
    if candidate.sample_time_ms < core.window_start_ms
        || candidate.sample_time_ms
            > core
                .window_start_ms
                .saturating_add(config.max_capture_delay_ms)
        || candidate.sample_time_ms.abs_diff(core.sample_time_ms)
            > config.max_capture_delay_ms as u64
    {
        return Err(Lead5mRejectionReasonV1::CaptureDelay);
    }
    if candidate.sample_time_ms > cutoff_ms || candidate.target_markout_ms > cutoff_ms {
        return Err(Lead5mRejectionReasonV1::FutureSource);
    }
    let probability = candidate
        .active_leg_up_probability
        .ok_or(Lead5mRejectionReasonV1::MissingProbability)?;
    if !probability.is_finite() || !(0.0..=1.0).contains(&probability) {
        return Err(Lead5mRejectionReasonV1::InvalidProbability);
    }
    let quote_age = candidate
        .active_leg_quote_age_ms
        .ok_or(Lead5mRejectionReasonV1::MissingQuoteAge)?;
    if quote_age < 0 {
        return Err(Lead5mRejectionReasonV1::InvalidQuoteAge);
    }
    if quote_age > config.max_quote_age_ms {
        return Err(Lead5mRejectionReasonV1::StaleQuote);
    }
    let spread = candidate
        .active_leg_spread
        .ok_or(Lead5mRejectionReasonV1::MissingSpread)?;
    if !spread.is_finite() || spread < 0.0 {
        return Err(Lead5mRejectionReasonV1::InvalidSpread);
    }
    if candidate
        .probability_change_10s
        .is_some_and(|value| !value.is_finite())
        || candidate
            .probability_change_30s
            .is_some_and(|value| !value.is_finite())
    {
        return Err(Lead5mRejectionReasonV1::InvalidProbabilityChange);
    }
    Ok(())
}
