use super::*;

fn print_lead5m_training_result(
    lead: &ten_minute_m0_lead5m::Lead5mTrainingResultV1,
    model_path: &Path,
    audit_path: &Path,
) {
    println!(
        "[Lead5m训练] 数据集={} · 核心={} · core_sha256={} · 配对选择={} · 历史留出={}",
        lead.audit.dataset_id,
        lead.audit.core_dataset_id,
        lead.audit.core_csv_sha256,
        lead.audit.paired_selection_events,
        lead.audit.paired_historical_holdout_events,
    );
    for (name, metrics) in &lead.audit.selection_benchmarks {
        println!(
            "  - {name}: 样本={} · Brier={:.6} · LogLoss={:.6} · AUC={} · 高置信错={}/{}",
            metrics.events,
            metrics.brier,
            metrics.log_loss,
            metrics
                .auc
                .map_or_else(|| "不可用".to_string(), |value| format!("{value:.6}")),
            metrics.high_confidence_wrong_rate.map_or_else(
                || "不可用".to_string(),
                |value| format!("{:.2}%", value * 100.0)
            ),
            metrics.high_confidence_events,
        );
    }
    let selected = lead.audit.candidate_audits.iter().find(|candidate| {
        candidate.model_version.as_deref() == lead.audit.selected_model_version.as_deref()
    });
    println!(
        "[Lead5m校准] OOF={} · Platt斜率={}",
        selected.map_or(0, |candidate| candidate.oof_events),
        selected
            .and_then(|candidate| candidate.platt_slope)
            .map_or_else(|| "不可用".to_string(), |value| format!("{value:.6}")),
    );
    if lead.audit.promoted {
        println!("[Lead5m状态] 候选通过历史选择门禁 · 研究模型，未接入 Paper/Live");
        println!("Lead5m模型: {}", model_path.display());
    } else {
        println!(
            "[Lead5m状态] 候选拒绝 · {} · 未创建或替换模型 · 研究模型，未接入 Paper/Live",
            lead.audit.blockers.join(";")
        );
    }
    println!("Lead5m审计: {}", audit_path.display());
}

pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::TenMinuteM0Train {
            config,
            path,
            dataset_dir,
            internal_model,
            poly_model,
            validation_state,
            lead5m_dataset_dir,
            lead5m_model,
            lead5m_audit,
        } => {
            let config = load_required_config(&config)?;
            let m0 = &config.ten_minute_m0_probability;
            anyhow::ensure!(m0.enabled, "ten-minute M0 probability research is disabled");
            anyhow::ensure!(
                !m0.allow_paper && !m0.allow_live && !m0.auto_register,
                "ten-minute M0 probability training must remain research-only"
            );
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let source_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let canonical_dataset_training = dataset_dir.is_some();
            let canonical_dataset_dir = dataset_dir.clone();
            let (rows, eligible_internal_features, input_status) = if let Some(dataset_dir) =
                dataset_dir
            {
                let verified = ten_minute_m0_dataset::load_verified_m0_dataset(&dataset_dir)?;
                let blocked = M0InternalFeature::ALL
                    .into_iter()
                    .filter(|feature| !verified.eligible_internal_features.contains(feature))
                    .map(|feature| feature.name())
                    .collect::<Vec<_>>();
                let rows = ten_minute_m0_probability::training_rows_from_core_rows(
                    &verified.core,
                    m0.poly_quote_max_age_ms,
                )?;
                let status = format!(
                    "[M0训练数据] 规范数据集={} · 核心={} · 拒绝={} · 增强={} · 合格特征={} · 屏蔽={}",
                    verified.manifest.dataset_id,
                    verified.manifest.core_rows,
                    verified.manifest.rejected_rows,
                    verified.manifest.microstructure_rows,
                    verified.eligible_internal_features.len(),
                    if blocked.is_empty() {
                        "无".to_string()
                    } else {
                        blocked.join(",")
                    },
                );
                (rows, verified.eligible_internal_features, status)
            } else {
                let path =
                    path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
                let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                    &path,
                    config.ten_minute_pricing.max_markout_lag_ms,
                    &config.ten_minute_candidate_mining.feature_version,
                    &source_protocol_hash,
                )?;
                let dataset = ten_minute_m0_probability::build_m0_dataset(
                    &loaded,
                    &source_protocol_hash,
                    config.ten_minute_pricing.sample_capture_max_delay_ms,
                )?;
                let rows = ten_minute_m0_probability::training_rows_from_dataset(
                    &dataset,
                    m0.poly_quote_max_age_ms,
                )?;
                let status = format!(
                    "[M0训练] 输入={} · M0接受={} · 非M0={} · 重复={} · 上下文缺失={} · 协议拒绝={}",
                    dataset.summary.input_rows,
                    dataset.summary.accepted_events,
                    dataset.summary.rejected_non_m0,
                    dataset.summary.rejected_duplicate_event,
                    dataset.summary.rejected_missing_context,
                    dataset.summary.rejected_protocol_mismatch,
                );
                (
                    rows,
                    M0InternalFeature::ALL.into_iter().collect::<BTreeSet<_>>(),
                    status,
                )
            };
            let model_protocol_hash = m0.protocol_hash();
            let trained =
                ten_minute_m0_probability::train_m0_models_with_eligible_internal_features(
                    &rows,
                    &model_protocol_hash,
                    &ten_minute_m0_probability::M0TrainingConfig::default(),
                    &eligible_internal_features,
                )?;
            println!("{input_status}");
            println!(
                "{}",
                trading_research::ten_minute_m0_cli::format_m0_candidate_audits(
                    "Internal",
                    &trained.internal_candidate_audits,
                )
            );
            if !trained.poly_candidate_audits.is_empty() {
                println!(
                    "{}",
                    trading_research::ten_minute_m0_cli::format_m0_candidate_audits(
                        "Poly",
                        &trained.poly_candidate_audits,
                    )
                );
            }
            let Some(selected_internal) = trained.internal_model.as_ref() else {
                if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) = (
                    lead5m_dataset_dir.as_ref(),
                    lead5m_model.as_ref(),
                    lead5m_audit.as_ref(),
                ) {
                    let core_dataset = canonical_dataset_dir
                        .as_deref()
                        .context("Lead5m training requires --dataset-dir")?;
                    let lead =
                        ten_minute_m0_lead5m::train_and_publish_lead5m_with_optional_internal(
                            lead_dataset,
                            core_dataset,
                            None,
                            lead_model,
                            lead_audit,
                            &ten_minute_m0_lead5m::Lead5mTrainingConfigV1::default(),
                        )?;
                    print_lead5m_training_result(&lead, lead_model, lead_audit);
                }
                println!(
                    "[M0状态] 无胜出模型 · 未覆盖已有模型 · 继续积累真实样本 · Paper/Live 未修改"
                );
                return Ok(());
            };
            let volatility_low_upper = selected_internal
                .training_summary
                .volatility_low_upper
                .context("M0 training did not freeze the low volatility boundary")?;
            let volatility_mid_upper = selected_internal
                .training_summary
                .volatility_mid_upper
                .context("M0 training did not freeze the mid volatility boundary")?;
            let requirements = ten_minute_m0_validation::M0ValidationRequirements {
                min_future_events: m0.min_future_events,
                min_future_span_hours: m0.min_future_span_hours,
                min_events_per_session: m0.min_events_per_session,
                min_events_per_volatility_bucket: m0.min_events_per_volatility_bucket,
                min_high_confidence_events: m0.min_high_confidence_events,
                max_ece: m0.max_ece,
                ..Default::default()
            };
            let sealed_oos_report = ten_minute_m0_validation::evaluate_m0_future_oos(
                &trained.internal_sealed_oos,
                &trained.poly_sealed_oos,
                selected_internal.trained_through_ms,
                volatility_low_upper,
                volatility_mid_upper,
                &requirements,
            );
            let frozen_at_ms = chrono::Utc::now().timestamp_millis();
            let future_report = ten_minute_m0_validation::evaluate_m0_future_oos(
                &[],
                &[],
                frozen_at_ms,
                volatility_low_upper,
                volatility_mid_upper,
                &requirements,
            );
            let validation = ten_minute_m0_validation::M0ValidationStateV1 {
                schema_version: ten_minute_m0_validation::M0_VALIDATION_SCHEMA_VERSION.to_string(),
                protocol_hash: model_protocol_hash.clone(),
                internal_model_version: selected_internal.model_version.clone(),
                poly_model_version: trained
                    .poly_model
                    .as_ref()
                    .map(|model| model.model_version.clone()),
                frozen_at_ms,
                historical_evaluation_kind: if canonical_dataset_training {
                    ten_minute_m0_validation::M0HistoricalEvaluationKind::HistoricalChronologicalHoldout
                } else {
                    ten_minute_m0_validation::M0HistoricalEvaluationKind::SealedOos
                },
                sealed_oos_internal_events: trained.internal_sealed_oos.clone(),
                sealed_oos_poly_events: trained.poly_sealed_oos.clone(),
                sealed_oos_report,
                future_internal_events: Vec::new(),
                future_poly_events: Vec::new(),
                future_report,
            };
            let internal_model =
                internal_model.unwrap_or_else(|| PathBuf::from(&m0.internal_model_path));
            let poly_model = poly_model.unwrap_or_else(|| PathBuf::from(&m0.poly_model_path));
            let validation_state =
                validation_state.unwrap_or_else(|| PathBuf::from(&m0.validation_state_path));
            anyhow::ensure!(
                !research_paths_refer_same_location(&internal_model, &poly_model)?
                    && !research_paths_refer_same_location(&internal_model, &validation_state,)?
                    && !research_paths_refer_same_location(&poly_model, &validation_state)?,
                "M0 Internal, Poly, and validation artifact paths must be different"
            );
            if let (Some(lead_model), Some(lead_audit)) =
                (lead5m_model.as_ref(), lead5m_audit.as_ref())
            {
                for existing in [&internal_model, &poly_model, &validation_state] {
                    anyhow::ensure!(
                        !research_paths_refer_same_location(lead_model, existing)?
                            && !research_paths_refer_same_location(lead_audit, existing)?,
                        "Lead5m artifacts must not overlap existing M0 artifacts"
                    );
                }
                anyhow::ensure!(
                    !research_paths_refer_same_location(lead_model, lead_audit)?,
                    "Lead5m model and audit paths must be different"
                );
            }

            trading_core::ten_minute_m0_model::validate_m0_model(selected_internal)?;
            if let Some(model) = &trained.poly_model {
                trading_core::ten_minute_m0_model::validate_m0_model(model)?;
            }
            let _artifact_lock =
                microstructure_freeze::acquire_freeze_state_lock(&validation_state)?;
            ten_minute_m0_probability::persist_m0_model_atomic(
                &internal_model,
                selected_internal,
                M0ModelKind::Internal,
                &model_protocol_hash,
            )?;
            if let Some(model) = &trained.poly_model {
                ten_minute_m0_probability::persist_m0_model_atomic(
                    &poly_model,
                    model,
                    M0ModelKind::PolyChallenger,
                    &model_protocol_hash,
                )?;
            }
            ten_minute_m0_validation::persist_m0_validation_state_atomic(
                &validation_state,
                &validation,
                &model_protocol_hash,
            )?;

            if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) =
                (lead5m_dataset_dir, lead5m_model, lead5m_audit)
            {
                let core_dataset = canonical_dataset_dir
                    .as_deref()
                    .context("Lead5m training requires --dataset-dir")?;
                let lead = ten_minute_m0_lead5m::train_and_publish_lead5m(
                    &lead_dataset,
                    core_dataset,
                    selected_internal,
                    &lead_model,
                    &lead_audit,
                    &ten_minute_m0_lead5m::Lead5mTrainingConfigV1::default(),
                )?;
                print_lead5m_training_result(&lead, &lead_model, &lead_audit);
            }

            println!(
                "[M0 Internal] {}={} · Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                if canonical_dataset_training {
                    "历史时间留出"
                } else {
                    "sealed OOS"
                },
                validation.sealed_oos_report.internal.events,
                validation.sealed_oos_report.internal.brier,
                validation.sealed_oos_report.internal.log_loss,
                validation.sealed_oos_report.internal.ece,
            );
            if let Some(poly) = &validation.sealed_oos_report.poly_comparison {
                println!(
                    "[M0 Poly挑战] 配对={} · Internal Brier={:.6} · Poly Brier={:.6} · 增强={}",
                    poly.matched_events,
                    poly.internal_brier,
                    poly.poly_brier,
                    if poly.enhancement_useful {
                        "有证据"
                    } else {
                        "未证明"
                    },
                );
            } else {
                println!("[M0 Poly挑战] 样本不足，未生成候选模型");
            }
            println!(
                "[M0状态] 研究概率 · 冻结后未来样本 0/{} · Paper/Live 未修改",
                requirements.min_future_events
            );
            println!("Internal模型: {}", internal_model.display());
            println!("验证状态: {}", validation_state.display());
        }

        Command::TenMinuteM0BuildDataset {
            config,
            settlement_db,
            markouts,
            microstructure_samples,
            depth_behavior,
            depth_delta,
            depth_compact_root,
            output_dir,
            dataset_id,
            cutoff_ms,
        } => {
            let config = load_required_config(&config)?;
            let cutoff_ms = cutoff_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
            let settlement_db =
                settlement_db.unwrap_or_else(|| PathBuf::from(&config.settlement.database_path));
            let markouts =
                markouts.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let microstructure_samples = microstructure_samples.unwrap_or_else(|| {
                PathBuf::from(&config.alert.microstructure_state_samples_csv_path)
            });
            let depth_behavior = depth_behavior
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_behavior_windows_csv_path));
            let depth_delta = depth_delta
                .unwrap_or_else(|| PathBuf::from(&config.alert.depth_delta_tape_csv_path));
            let explicit_depth_compact_root = depth_compact_root.is_some();
            let depth_compact_root = depth_compact_root.unwrap_or_else(|| {
                PathBuf::from(&config.microstructure_samples.depth_compact_archive_root)
            });
            let output_dir = output_dir.unwrap_or_else(|| PathBuf::from("artifacts/research_runs"));
            let dataset_id =
                dataset_id.unwrap_or_else(|| format!("ten_minute_m0_dataset_{cutoff_ms}"));
            let input_protocol = config.ten_minute_pricing.candidate_input_protocol();
            let protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let admission = ten_minute_m0_dataset::M0CoreAdmissionConfigV1 {
                expected_adapter_version: "ten_minute_pricing_adapter.v1".to_string(),
                expected_payload_version: "ten_minute_pricing_payload.v1".to_string(),
                expected_result_version: "ten_minute_pricing_result.v1".to_string(),
                expected_feature_version: config
                    .ten_minute_candidate_mining
                    .feature_version
                    .clone(),
                expected_protocol_hash: protocol_hash,
                expected_price_protocol: "first-post-boundary-agg-trade.v1".to_string(),
                sample_capture_max_delay_ms: config.ten_minute_pricing.sample_capture_max_delay_ms,
                max_settlement_lag_ms: config.ten_minute_pricing.max_markout_lag_ms,
            };
            let snapshot = ten_minute_m0_dataset::load_core_sqlite_snapshot(
                &settlement_db,
                cutoff_ms,
                &admission,
            )?;
            anyhow::ensure!(!snapshot.accepted.is_empty(), "M0 core snapshot is empty");
            let reconciliation = ten_minute_m0_dataset::reconcile_m0_core_with_markouts(
                &snapshot.accepted,
                &markouts,
                cutoff_ms,
                &admission,
            )?;
            anyhow::ensure!(
                reconciliation.conflicts.is_empty(),
                "M0 SQLite/CSV reconciliation has {} conflicts",
                reconciliation.conflicts.len()
            );
            let lower_ms = snapshot
                .accepted
                .first()
                .map(|row| row.sample_time_ms.saturating_sub(120_000))
                .unwrap_or(cutoff_ms);
            if explicit_depth_compact_root {
                anyhow::ensure!(
                    depth_compact_root.is_dir(),
                    "explicit compact depth root does not exist: {}",
                    depth_compact_root.display()
                );
            }
            let use_compact_depth = depth_compact_root.is_dir();
            let microstructure = if use_compact_depth {
                let range = trading_infra::depth_compact_archive::load_compact_depth_range(
                    &depth_compact_root,
                    &config.futures_pair,
                    lower_ms,
                    cutoff_ms,
                )?;
                println!(
                    "[M0盘口源] compact.v1 · 秒={} / {} · 缺失={} · finalized={} · staging={} · 质量={:?}",
                    range.coverage.observed_seconds,
                    range.coverage.requested_seconds,
                    range.coverage.missing_seconds,
                    range.coverage.finalized_partitions,
                    range.coverage.staging_partitions,
                    range.coverage.quality,
                );
                snapshot
                    .accepted
                    .iter()
                    .map(|row| {
                        ten_minute_m0_dataset::aggregate_compact_causal_microstructure(
                            row,
                            &range.rows,
                        )
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?
            } else {
                let source = ten_minute_m0_dataset::load_microstructure_source_files(
                    &depth_delta,
                    &depth_behavior,
                    &microstructure_samples,
                    lower_ms,
                    cutoff_ms,
                )?;
                snapshot
                    .accepted
                    .iter()
                    .map(|row| ten_minute_m0_dataset::aggregate_causal_microstructure(row, &source))
                    .collect::<anyhow::Result<Vec<_>>>()?
            }
                .into_iter()
                .filter(|row| {
                    row.windows.values().any(|window| {
                        window.depth_row_count > 0
                            || window.behavior_row_count > 0
                            || window.state_row_count > 0
                    })
                })
                .collect::<Vec<_>>();
            let all_observations =
                ten_minute_m0_dataset::core_feature_observations(&snapshot.accepted)?;
            let training_len = (all_observations.len() * 60 / 100).max(1);
            let feature_audit = ten_minute_m0_dataset::audit_feature_eligibility(
                &all_observations[..training_len],
                &ten_minute_m0_dataset::M0DatasetQualityConfigV1::default(),
            )?;
            let result = ten_minute_m0_dataset::write_m0_dataset_artifacts(
                &output_dir,
                &ten_minute_m0_dataset::M0DatasetArtifactsInputV1 {
                    dataset_id,
                    core_snapshot: snapshot,
                    microstructure,
                    feature_audit,
                    reconciliation,
                },
            )?;
            println!(
                "[M0数据集] 核心={} · 拒绝={} · 增强={} · 对账={} · 输出 {}",
                result.manifest.core_rows,
                result.manifest.rejected_rows,
                result.manifest.microstructure_rows,
                result.manifest.core_rows,
                result.output_dir.display()
            );
        }

        Command::TenMinuteM0BuildLead5mDataset {
            core_dataset_dir,
            poly_markouts,
            output_dir,
            dataset_id,
            max_capture_delay_ms,
            max_quote_age_ms,
        } => {
            let result = ten_minute_m0_lead5m::build_lead5m_dataset(
                &core_dataset_dir,
                &poly_markouts,
                &output_dir,
                &ten_minute_m0_lead5m::Lead5mDatasetBuildConfigV1 {
                    dataset_id,
                    max_capture_delay_ms,
                    max_quote_age_ms,
                },
            )?;
            println!(
                "[Lead5m数据集] 核心={} · 纳入={} · 拒绝={} · parser拒绝={} · 输出 {}",
                result.audit.core_rows,
                result.audit.admitted_rows,
                result.audit.rejected_events,
                result.audit.source_parser_rejected_rows,
                result.output_dir.display(),
            );
            for (reason, count) in &result.audit.rejection_counts {
                println!("  - {reason:?}: {count}");
            }
            println!("[状态] 研究数据集 · Lead5m 与十分钟 Poly 分离 · 未接入 Paper/Live");
        }

        Command::TenMinuteM0Lead5mOos { command } => match command {
            TenMinuteM0Lead5mOosCommand::Init {
                reference_dataset_dir,
                poly_markouts,
                output_dir,
                freeze_at_ms,
                max_spread,
            } => {
                ten_minute_m0_lead5m_oos::initialize_lead5m_future_oos(
                    &reference_dataset_dir,
                    &poly_markouts,
                    &output_dir,
                    freeze_at_ms.unwrap_or_else(|| chrono::Utc::now().timestamp_millis()),
                    max_spread,
                    &ten_minute_m0_lead5m_oos::Lead5mFutureRequirementsV1::default(),
                )?;
                println!(
                    "{}",
                    trading_research::ten_minute_m0_lead5m_oos_cli::format_lead5m_future_files(
                        &output_dir
                    )?
                );
            }
            TenMinuteM0Lead5mOosCommand::Update {
                poly_markouts,
                output_dir,
            } => {
                let result = ten_minute_m0_lead5m_oos::update_lead5m_future_oos(
                    &poly_markouts,
                    &output_dir,
                )?;
                println!(
                    "{}",
                    trading_research::ten_minute_m0_lead5m_oos_cli::format_lead5m_future_report(
                        &result.state,
                        &result.report,
                    )
                );
            }
            TenMinuteM0Lead5mOosCommand::Status {
                output_dir,
                watch,
                interval_ms,
            } => {
                trading_research::ten_minute_m0_lead5m_oos_cli::run_lead5m_future_status(
                    &output_dir,
                    watch,
                    interval_ms,
                )
                .await?;
            }
        },

        _ => unreachable!("non-M0 command routed to M0 dispatcher"),
    }
    Ok(())
}
