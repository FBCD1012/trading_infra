use super::*;

pub(super) fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        Command::CrossMarketProbabilityReport { config, path } => {
            let config = load_required_config(&config)?;
            let path = path.unwrap_or_else(|| {
                PathBuf::from(&config.cross_market_probability.signals_csv_path)
            });
            let report = cross_market_probability::build_report(&path)?;
            println!("{}", cross_market_probability::format_report(&report));
        }

        Command::TenMinutePricingReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let expected_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                &path,
                config.ten_minute_pricing.max_markout_lag_ms,
                &config.ten_minute_candidate_mining.feature_version,
                &expected_protocol_hash,
            )?;
            let report = ten_minute_pricing::build_ten_minute_pricing_report(
                &loaded.accepted,
                ten_minute_pricing::TenMinutePricingReportConfig {
                    train_fraction,
                    ece_bins,
                    bootstrap_iterations,
                    ..Default::default()
                },
            )?;
            println!(
                "输入={} 接受={} 拒绝旧schema={} 迟到={} 不完整={} 合约冲突={}",
                loaded.input_rows,
                loaded.accepted.len(),
                loaded.rejected_legacy_schema,
                loaded.rejected_late,
                loaded.rejected_incomplete,
                loaded.rejected_inconsistent_contract
            );
            println!(
                "{}",
                ten_minute_pricing::format_ten_minute_pricing_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.ten_minute_pricing_report_template,
                    None,
                    None,
                )
            });
            let output_json = ten_minute_pricing::write_ten_minute_pricing_report_compressed(
                &report,
                &output_json,
            )?;
            println!("10分钟定价研究 JSON.GZ 已写入 {}", output_json.display());
        }
        Command::PolyTwoLegReport {
            config,
            path,
            train_fraction,
            ece_bins,
            bootstrap_iterations,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&path)?;
            let report = poly_two_leg_report::build_poly_two_leg_report(
                &loaded.rows,
                &loaded.source_files,
                poly_two_leg_report::PolyTwoLegReportConfig {
                    train_fraction,
                    training_event_count: None,
                    ece_bins,
                    bootstrap_iterations,
                },
            )?;
            println!(
                "输入={} 接受={} 拒绝={} 来源文件={}",
                loaded.input_rows,
                loaded.rows.len(),
                loaded.rejected_rows,
                loaded.source_files.len()
            );
            println!(
                "{}",
                poly_two_leg_report::format_poly_two_leg_report(&report)
            );
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.research_outputs.poly_two_leg_report_template,
                    None,
                    None,
                )
            });
            let budget_root = output_json
                .parent()
                .unwrap_or_else(|| Path::new("artifacts/research_runs"));
            let output_json = poly_two_leg_report::write_poly_two_leg_report_compressed(
                &report,
                &output_json,
                budget_root,
                config.storage.research_budget_bytes,
            )?;
            println!("两腿概率研究 JSON.GZ 已写入 {}", output_json.display());
        }

        Command::CrossMarketFusionUpdate {
            config,
            path,
            dataset,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            let governance = &config.poly_two_leg_research.governance;
            anyhow::ensure!(
                governance.enabled,
                "cross-market fusion governance is disabled"
            );
            anyhow::ensure!(
                !governance.auto_register_paper && !governance.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.poly_two_leg_research.markouts_path));
            let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&path)?;
            let window_rows = loaded
                .rows
                .iter()
                .filter(|row| {
                    row.sample_time_ms >= window_start_ms && row.sample_time_ms < window_end_ms
                })
                .cloned()
                .collect::<Vec<_>>();
            let expected_event_ids = complete_timed_poly_event_ids(
                &window_rows,
                &expected_poly_two_leg_event_ids(window_start_ms, window_end_ms)?,
            );
            anyhow::ensure!(
                !expected_event_ids.is_empty(),
                "fusion window has no complete timely event phases"
            );
            let rows = window_rows
                .into_iter()
                .filter(|row| row.timely && expected_event_ids.contains(&row.event_cluster_id))
                .collect::<Vec<_>>();
            let observations = rows
                .iter()
                .filter_map(|row| {
                    parse_sample_phase(&row.sample_phase).map(|phase| {
                        cross_market_fusion_state::FusionGovernanceObservation {
                            event_id: row.event_cluster_id.clone(),
                            sample_time_ms: row.sample_time_ms,
                            phase,
                        }
                    })
                })
                .collect::<Vec<_>>();
            anyhow::ensure!(
                observations.len() == rows.len(),
                "fusion window contains an unsupported sample phase"
            );
            let mut versions = cross_market_fusion_state::FusionVersionBinding {
                markov_model_version: single_channel_version(&rows, |row| {
                    &row.markov_model_version
                }),
                binance_model_version: single_channel_version(&rows, |row| {
                    &row.binance_model_version
                }),
                fusion_model_version: single_channel_version(&rows, |row| {
                    &row.fusion_model_version
                }),
                feature_version: "poly-two-leg-context-v3-anchor".to_string(),
                time_protocol_version: "poly-two-leg-time-v1".to_string(),
                payout_version: "event-contract-0.8--1.v1".to_string(),
                sample_schema_version: "poly_two_leg_sample.v2".to_string(),
                markout_schema_version: "poly_two_leg_markout.v2".to_string(),
            };
            let state_path = state_path.unwrap_or_else(|| PathBuf::from(&governance.state_path));
            let _state_lock = cross_market_fusion_state::acquire_fusion_state_lock(&state_path)?;
            let mut state = cross_market_fusion_state::load_fusion_state(&state_path)?;
            let dataset = match dataset {
                FusionDatasetArg::Auto => {
                    if matches!(
                        state.stage,
                        cross_market_fusion_state::FusionGovernanceStage::CollectingCalibration
                            | cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen
                            | cross_market_fusion_state::FusionGovernanceStage::FusionTraining
                    ) {
                        cross_market_fusion_state::FusionDataset::Calibration
                    } else {
                        cross_market_fusion_state::FusionDataset::FutureValidation
                    }
                }
                FusionDatasetArg::Calibration => {
                    cross_market_fusion_state::FusionDataset::Calibration
                }
                FusionDatasetArg::FutureValidation => {
                    cross_market_fusion_state::FusionDataset::FutureValidation
                }
            };
            if dataset == cross_market_fusion_state::FusionDataset::Calibration
                && let Some(binding) = &state.version_binding
            {
                versions.markov_model_version = binding.markov_model_version.clone();
                versions.binance_model_version = binding.binance_model_version.clone();
                versions.fusion_model_version = binding.fusion_model_version.clone();
            }
            let mut calibration_ids = state
                .calibration_events
                .keys()
                .cloned()
                .collect::<BTreeSet<_>>();
            let mut validation_ids = state.validation_events.clone();
            match dataset {
                cross_market_fusion_state::FusionDataset::Calibration => {
                    calibration_ids.extend(expected_event_ids.iter().cloned());
                }
                cross_market_fusion_state::FusionDataset::FutureValidation => {
                    validation_ids.extend(expected_event_ids.iter().cloned());
                }
            }
            let evidence = if dataset == cross_market_fusion_state::FusionDataset::FutureValidation
            {
                anyhow::ensure!(
                    !calibration_ids.is_empty() && !validation_ids.is_empty(),
                    "future validation requires frozen calibration and future event IDs"
                );
                let mut governance_rows = loaded
                    .rows
                    .iter()
                    .filter(|row| {
                        calibration_ids.contains(&row.event_cluster_id)
                            || validation_ids.contains(&row.event_cluster_id)
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                if let Ok(markov) = trading_system::alpha::load_frozen_poly_markov_model(Path::new(
                    &config.poly_two_leg_research.markov_model_path,
                )) {
                    cross_market_fusion_training::replay_prior_poly_projections(
                        &mut governance_rows,
                        &markov,
                    );
                }
                let calibration_through_ms = governance_rows
                    .iter()
                    .filter(|row| calibration_ids.contains(&row.event_cluster_id))
                    .map(|row| row.target_markout_ms)
                    .max()
                    .context("calibration rows are missing from the fusion report")?;
                let validation_from_ms = governance_rows
                    .iter()
                    .filter(|row| validation_ids.contains(&row.event_cluster_id))
                    .map(|row| row.sample_time_ms)
                    .min()
                    .context("future rows are missing from the fusion report")?;
                anyhow::ensure!(
                    calibration_through_ms < validation_from_ms,
                    "fusion calibration settlement is not strictly prior to future validation"
                );
                let research_report = poly_two_leg_report::build_poly_two_leg_report(
                    &governance_rows,
                    &loaded.source_files,
                    poly_two_leg_report::PolyTwoLegReportConfig {
                        train_fraction: 0.0,
                        training_event_count: Some(calibration_ids.len()),
                        ece_bins: 10,
                        bootstrap_iterations: 2_000,
                    },
                )?;
                Some(cross_market_fusion_state::FusionValidationEvidence {
                    eligible_fused_events: research_report.fused_metrics.independent_events,
                    eligible_action_events: research_report.actionable_events,
                    eligible_complete_windows: research_report.two_hour_windows,
                    fused_ece: research_report.fused_metrics.ece,
                    fused_brier: research_report.fused_metrics.brier,
                    benchmark_brier: BTreeMap::from_iter(
                        [
                            research_report
                                .poly_metrics
                                .brier
                                .map(|value| ("poly_only".to_string(), value)),
                            research_report
                                .binance_metrics
                                .brier
                                .map(|value| ("binance_only".to_string(), value)),
                            research_report
                                .base_rate_metrics
                                .brier
                                .map(|value| ("base_rate".to_string(), value)),
                            research_report
                                .logistic_metrics
                                .brier
                                .map(|value| ("logistic".to_string(), value)),
                        ]
                        .into_iter()
                        .flatten(),
                    ),
                    event_payoff_ev_ci_lower_r: research_report.condition_ev_ci_lower_r,
                    edge_vs_baseline_ci_lower_r: research_report.edge_ci_lower_r,
                    positive_edge_window_ratio: research_report.positive_edge_window_ratio,
                    drift_detected: channel_versions_are_mixed(&rows),
                })
            } else {
                None
            };
            let update = cross_market_fusion_state::FusionWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                dataset,
                expected_event_ids,
                observations,
                evidence,
                versions,
            };
            let mut report =
                cross_market_fusion_state::apply_fusion_window(&mut state, governance, &update)?;
            if report.stage == cross_market_fusion_state::FusionGovernanceStage::MarkovFrozen {
                let calibration_rows = loaded
                    .rows
                    .iter()
                    .filter(|row| state.calibration_events.contains_key(&row.event_cluster_id))
                    .cloned()
                    .collect::<Vec<_>>();
                let readiness = cross_market_fusion_training::cross_market_model_suite_readiness(
                    &calibration_rows,
                    0.70,
                )?;
                if !readiness.blockers.is_empty() {
                    println!(
                        "[融合训练][等待] Markov原始事件={} | Fusion完整事件={} | blockers={}",
                        readiness.raw_complete_events,
                        readiness.fusion_complete_events,
                        readiness.blockers.join(";")
                    );
                    report = cross_market_fusion_state::wait_for_fusion_training_inputs(
                        &mut state,
                        readiness.blockers,
                    )?;
                } else {
                    let suite = cross_market_fusion_training::train_cross_market_model_suite(
                        &calibration_rows,
                        0.70,
                    )?;
                    cross_market_fusion_training::persist_cross_market_model_suite(
                        &suite,
                        Path::new(&config.poly_two_leg_research.markov_model_path),
                        Path::new(&config.poly_two_leg_research.fusion_model_path),
                    )?;
                    let binance_model_version =
                        single_channel_version(&calibration_rows, |row| &row.binance_model_version);
                    anyhow::ensure!(
                        binance_model_version != "unavailable"
                            && !binance_model_version.starts_with("mixed:"),
                        "calibration rows do not bind one frozen Binance fair model"
                    );
                    report = cross_market_fusion_state::activate_frozen_fusion_models(
                        &mut state,
                        suite.markov.model_version.clone(),
                        binance_model_version,
                        suite.fusion.model_version.clone(),
                    )?;
                    println!(
                        "[融合训练] Markov事件={} | Fusion事件={} | models=Research-only",
                        suite.markov_training_events, suite.fusion_training_events
                    );
                }
            }
            cross_market_fusion_state::persist_fusion_state_atomic(&state_path, &state)?;
            if let Some(output_json) = output_json {
                cross_market_fusion_state::persist_fusion_report_atomic(&output_json, &report)?;
            }
            println!(
                "[融合治理] stage={:?} | calibration={} | future={} | windows={} | Paper/Live=false | blockers={}",
                report.stage,
                report.calibration_events,
                report.validation_events,
                report.complete_validation_windows,
                if report.blockers.is_empty() {
                    "none".to_string()
                } else {
                    report.blockers.join(";")
                }
            );
        }

        Command::TenMinuteCandidateUpdate {
            config,
            path,
            window_id,
            window_start_ms,
            window_end_ms,
            finalized_at_ms,
            state_path,
            output_json,
        } => {
            let config = load_required_config(&config)?;
            anyhow::ensure!(
                config.ten_minute_candidate_mining.enabled,
                "ten-minute candidate mining is disabled"
            );
            anyhow::ensure!(
                !config.ten_minute_candidate_mining.auto_register_paper
                    && !config.ten_minute_candidate_mining.auto_register_live,
                "automatic Paper or Live registration is forbidden"
            );
            let input_protocol =
                candidate_state::CandidateInputProtocol::from(&config.ten_minute_pricing);
            let expected_protocol_hash = candidate_state::candidate_protocol_hash(
                &config.ten_minute_candidate_mining,
                &input_protocol,
            );
            let path =
                path.unwrap_or_else(|| PathBuf::from(&config.ten_minute_pricing.markouts_path));
            let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                &path,
                config.ten_minute_pricing.max_markout_lag_ms,
                &config.ten_minute_candidate_mining.feature_version,
                &expected_protocol_hash,
            )?;
            let observations = loaded
                .accepted
                .iter()
                .filter(|record| {
                    record.sample_time_ms >= window_start_ms
                        && record.sample_time_ms < window_end_ms
                })
                .filter_map(candidate_features::observation_from_record)
                .collect::<Vec<_>>();
            anyhow::ensure!(
                !observations.is_empty(),
                "ten-minute candidate window contains no complete typed observations"
            );
            let window = candidate_state::CandidateWindowUpdate {
                window_id,
                window_start_ms,
                window_end_ms,
                finalized_at_ms,
                observations,
            };
            let state_path = state_path
                .unwrap_or_else(|| PathBuf::from(&config.ten_minute_candidate_mining.state_path));
            let output_json = output_json.unwrap_or_else(|| {
                render_research_output_path(
                    &config.ten_minute_candidate_mining.report_template,
                    Some(window_start_ms),
                    Some(window_end_ms),
                )
            });
            anyhow::ensure!(
                !research_paths_refer_same_location(&state_path, &output_json)?,
                "candidate state path and report path must be different"
            );
            let fair_model_path =
                PathBuf::from(&config.ten_minute_candidate_mining.fair_model_path);
            anyhow::ensure!(
                !research_paths_refer_same_location(&state_path, &fair_model_path)?
                    && !research_paths_refer_same_location(&output_json, &fair_model_path)?,
                "candidate state, report, and fair-model paths must be different"
            );
            let _state_lock = microstructure_freeze::acquire_freeze_state_lock(&state_path)?;
            let mut state = candidate_state::load_candidate_state(&state_path)?;
            let update = candidate_state::apply_candidate_window(
                &mut state,
                &config.ten_minute_candidate_mining,
                &input_protocol,
                &window,
            )?;
            candidate_state::persist_candidate_state_atomic(&state_path, &state)?;
            if let Some(model) = &state.fair_model {
                candidate_state::persist_fair_model_atomic(&fair_model_path, model)?;
            }

            let candidate_summaries = state
                .candidates
                .values()
                .map(|candidate| {
                    serde_json::json!({
                        "id": &candidate.id,
                        "status": candidate.status,
                        "frozen_at_ms": candidate.frozen_at_ms,
                        "signature": &candidate.signature,
                        "discovery": &candidate.discovery_at_freeze,
                        "validation": &candidate.validation,
                    })
                })
                .collect::<Vec<_>>();
            let report = serde_json::json!({
                "schema_version": candidate_state::CANDIDATE_STATE_SCHEMA_VERSION,
                "protocol_hash": &state.protocol_hash,
                "governance_policy_hash": &state.governance_policy_hash,
                "generated_at_ms": finalized_at_ms,
                "window": {
                    "id": window.window_id,
                    "start_ms": window_start_ms,
                    "end_ms": window_end_ms,
                    "finalized_at_ms": finalized_at_ms,
                    "observations": window.observations.len(),
                },
                "input": {
                    "rows": loaded.input_rows,
                    "accepted": loaded.accepted.len(),
                    "rejected_legacy_schema": loaded.rejected_legacy_schema,
                    "rejected_late": loaded.rejected_late,
                    "rejected_incomplete": loaded.rejected_incomplete,
                    "rejected_inconsistent_contract": loaded.rejected_inconsistent_contract,
                    "rejected_protocol_mismatch": loaded.rejected_protocol_mismatch,
                "rejected_settlement_source": loaded.rejected_settlement_source,
                },
                "update": &update,
                "bins": &state.bins,
                "fair_model": &state.fair_model,
                "model_validation": &update.model_validation,
                "drift": &state.drift,
                "discovery_count": state.discoveries.len(),
                "candidates": candidate_summaries,
                "paper_live_unchanged": true,
            });
            candidate_state::persist_candidate_report_atomic(&output_json, &report)?;
            let sessions = &update.calibration_readiness.session_events;
            let model_status = match (
                &state.fair_model,
                &update.model_validation,
                &update.fair_model_training_error,
            ) {
                (_, _, Some(_)) => "TrainingError",
                (Some(model), _, _) if model.shadow_actionable => "Actionable",
                (Some(_), _, _) => "Validating",
                (None, _, _) => "Provisional",
            };
            println!(
                "[TMP] window={} | calibration={}/{} span={:.1}/{}h sessions=A{}/E{}/U{} | model={} drift={:?} | tested={} frozen={} candidates={} | Paper/Live=unchanged | report={}",
                update.window_id,
                update.calibration_events,
                config.ten_minute_candidate_mining.calibration_min_events,
                update.calibration_readiness.span_hours,
                config
                    .ten_minute_candidate_mining
                    .calibration_min_span_hours,
                sessions
                    .get(&MarketSession::Asia)
                    .copied()
                    .unwrap_or_default(),
                sessions
                    .get(&MarketSession::Europe)
                    .copied()
                    .unwrap_or_default(),
                sessions
                    .get(&MarketSession::Us)
                    .copied()
                    .unwrap_or_default(),
                model_status,
                update.drift.status,
                update.tested_candidates,
                update.newly_frozen.len(),
                update.candidate_count,
                output_json.display()
            );
        }

        _ => unreachable!("non-report command routed to research report dispatcher"),
    }
    Ok(())
}
