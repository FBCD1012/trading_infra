use super::*;

pub(super) fn dispatch_m2(command: TenMinuteM2Command) -> anyhow::Result<()> {
    match command {
        TenMinuteM2Command::Dataset {
            markouts,
            microstructure,
            output,
            max_markout_lag_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(
                output != markouts && output != microstructure,
                "M2 output path must differ from every input path"
            );
            let dataset = ten_minute_m2::build_m2_dataset(
                &markouts,
                &microstructure,
                &ten_minute_m2::M2DatasetConfig {
                    max_markout_lag_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_m2::M2DatasetConfig::default()
                },
            )?;
            ten_minute_m2::persist_m2_dataset_atomic(&output, &dataset)?;
            println!("M2 数据集 · 历史发现回放 · 不可执行");
            println!(
                "事件={} · 有效事件={} · 行={} · 重复={}",
                dataset.manifest.independent_events,
                dataset.manifest.scored_events,
                dataset.rows.len(),
                dataset.manifest.duplicate_markout_rows
            );
            println!("输出 {}", output.display());
        }
        TenMinuteM2Command::Train {
            dataset,
            output_dir,
            min_events,
            seed,
        } => {
            anyhow::ensure!(
                dataset != output_dir,
                "M2 dataset and output directory must differ"
            );
            let dataset_value = ten_minute_m2::load_m2_dataset(&dataset)?;
            let config = ten_minute_m2::M2TrainingConfig {
                min_events,
                seed,
                ..ten_minute_m2::M2TrainingConfig::default()
            };
            let protocol_hash = format!(
                "{}:{}:{}",
                dataset_value.manifest.schema_version,
                dataset_value.manifest.markout_source.sha256,
                dataset_value.manifest.microstructure_source.sha256
            );
            let mut reports = Vec::new();
            for candidate in ten_minute_m2::M2Candidate::ALL {
                let output = ten_minute_m2::train_m2_candidate(
                    &dataset_value.rows,
                    candidate,
                    &protocol_hash,
                    &config,
                )?;
                let model_path = output_dir.join(format!("{}.json", candidate.name()));
                ten_minute_m2::persist_m2_model_atomic(&model_path, &output.model)?;
                reports.push(output.report);
            }
            let report_path = output_dir.join("training_report.json");
            ten_minute_m2::persist_m2_report_atomic(&report_path, &reports)?;
            println!("M2 模型训练 · 历史发现回放 · 不可执行");
            for report in &reports {
                println!(
                    "{} · WF事件={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · 状态={:?}",
                    report.candidate.name(),
                    report.walk_forward_metrics.events,
                    report.walk_forward_metrics.brier,
                    report.walk_forward_metrics.log_loss,
                    report.walk_forward_metrics.auc,
                    report.state
                );
            }
            println!("报告 {}", report_path.display());
        }
        TenMinuteM2Command::Validate { model } => {
            let model_value = ten_minute_m2::load_m2_model(&model)?;
            println!("M2 模型验证 · 不可执行");
            println!(
                "候选={} · 训练事件={} · 截止={} · 状态={:?}",
                model_value.candidate.name(),
                model_value.training_summary.independent_events,
                model_value.trained_through_ms,
                model_value.state
            );
            println!("阻断={}", model_value.blockers.join(","));
        }
        TenMinuteM2Command::Status { output_dir } => {
            let report_path = output_dir.join("training_report.json");
            let bytes = fs::read(&report_path)
                .with_context(|| format!("failed to read {}", report_path.display()))?;
            let reports: Vec<ten_minute_m2::M2CandidateTrainingReport> =
                serde_json::from_slice(&bytes).context("invalid M2 training report")?;
            println!("M2 研究状态 · 历史发现回放 · 正式OOS=0 · 不可执行");
            for report in reports {
                println!(
                    "{} · 样本={} · Brier={:.6} · AUC={:.6} · 阻断={}",
                    report.candidate.name(),
                    report.walk_forward_metrics.events,
                    report.walk_forward_metrics.brier,
                    report.walk_forward_metrics.auc,
                    report.blockers.join(",")
                );
            }
        }
        TenMinuteM2Command::Oos { command } => match command {
            TenMinuteM2OosCommand::Init {
                markouts,
                microstructure,
                models_dir,
                output_dir,
            } => {
                anyhow::ensure!(markouts.is_file(), "M2 OOS markout source is missing");
                anyhow::ensure!(
                    microstructure.is_file(),
                    "M2 OOS microstructure source is missing"
                );
                let models = ten_minute_m2::M2Candidate::ALL
                    .into_iter()
                    .map(|candidate| {
                        ten_minute_m2::load_m2_model(
                            &models_dir.join(format!("{}.json", candidate.name())),
                        )
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                let identity = ten_minute_m2::build_m2_future_identity(
                    markouts,
                    microstructure,
                    &models,
                    &ten_minute_m2::M2FutureConfig::default(),
                )?;
                let result =
                    ten_minute_m2::initialize_m2_future_oos(&output_dir, &identity, &models)?;
                print_m2_future_status("已初始化", identity.frozen_cutoff_ms, 0, &result.report);
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM2OosCommand::Update { output_dir } => {
                let result = ten_minute_m2::update_m2_future_oos(&output_dir)?;
                print_m2_future_status(
                    "已更新",
                    result.state.identity.frozen_cutoff_ms,
                    result.added_events,
                    &result.report,
                );
            }
            TenMinuteM2OosCommand::Status { output_dir } => {
                let state = ten_minute_m2::load_m2_future_state(&output_dir)?;
                let report = ten_minute_m2::load_m2_future_report(&output_dir)?;
                anyhow::ensure!(
                    report.identity_sha256 == state.identity.identity_sha256,
                    "M2 future OOS state/report identity mismatch"
                );
                print_m2_future_status("状态", state.identity.frozen_cutoff_ms, 0, &report);
            }
        },
        TenMinuteM2Command::Shadow { command } => match command {
            TenMinuteM2ShadowCommand::Update {
                output_dir,
                samples,
            } => {
                anyhow::ensure!(samples.is_file(), "M2 live sample source is missing");
                let result = ten_minute_m2::update_m2_live_shadow(&output_dir, &samples)?;
                print_m2_live_status("已更新", result.appended_rows, &result.state);
            }
            TenMinuteM2ShadowCommand::Status { output_dir } => {
                let state = ten_minute_m2::load_m2_live_state(&output_dir)?;
                print_m2_live_status("状态", 0, &state);
            }
        },
        TenMinuteM2Command::CalibrateV3 { command } => match command {
            TenMinuteM3V3Command::FitV31 {
                source_v2_dir,
                output_dir,
                cutoff_ms,
                min_events,
                outer_initial_training_events,
                outer_fold_events,
                inner_initial_training_events,
                inner_fold_events,
            } => {
                let output = ten_minute_m2::fit_m3_v3_1_from_v2_source(
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V31NestedConfig {
                        frozen_cutoff_ms: cutoff_ms,
                        min_events,
                        outer_initial_training_events,
                        outer_fold_events,
                        inner_initial_training_events,
                        inner_fold_events,
                        ..ten_minute_m2::M3V31NestedConfig::default()
                    },
                )?;
                let mut selections = BTreeMap::<String, usize>::new();
                for fold in &output.report.folds {
                    *selections
                        .entry(fold.selected_method_name.clone())
                        .or_default() += 1;
                }
                println!("M3-v3.1 校准挑战者 · 嵌套时间OOF · 研究专用 · 不可执行");
                println!(
                    "冻结开发截止={} · 开发事件={} · 外层OOF事件={} · 外层折数={}",
                    output.report.frozen_cutoff_ms,
                    output.report.development_events,
                    output.report.outer_oof_events,
                    output.report.folds.len()
                );
                println!(
                    "原始M3-v2 Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                    output.report.raw_outer_metrics.brier,
                    output.report.raw_outer_metrics.log_loss,
                    output.report.raw_outer_metrics.ece
                );
                println!(
                    "嵌套挑战者 Brier={:.6} · LogLoss={:.6} · ECE={:.6}",
                    output.report.challenger_outer_metrics.brier,
                    output.report.challenger_outer_metrics.log_loss,
                    output.report.challenger_outer_metrics.ece
                );
                println!(
                    "最终方法={} · 外层选择={}",
                    output.report.selected_final_spec.name(),
                    selections
                        .into_iter()
                        .map(|(method, count)| format!("{method}:{count}"))
                        .collect::<Vec<_>>()
                        .join(" / ")
                );
                println!(
                    "候选={} · 阻断={}",
                    if output.report.accepted {
                        "已接受"
                    } else {
                        "已拒绝"
                    },
                    if output.report.blockers.is_empty() {
                        "无".to_string()
                    } else {
                        output.report.blockers.join(",")
                    }
                );
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Fit {
                source_v2_dir,
                output_dir,
                cutoff_ms,
                min_events,
                min_training_events,
                fold_events,
            } => {
                let output = ten_minute_m2::fit_m3_v3_from_v2_source(
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V3FitConfig {
                        frozen_cutoff_ms: cutoff_ms,
                        min_events,
                        min_training_events,
                        fold_events,
                        ..ten_minute_m2::M3V3FitConfig::default()
                    },
                )?;
                println!("M3-v3 校准 · 历史时间序列OOF · 研究专用 · 不可执行");
                println!(
                    "冻结开发截止={} · 开发事件={} · OOF事件={} · 折数={}",
                    output.report.frozen_cutoff_ms,
                    output.report.development_events,
                    output.report.oof_events,
                    output.report.folds.len()
                );
                println!(
                    "原始M3-v2 Brier={:.6} · LogLoss={:.6}",
                    output.report.raw_oof_metrics.brier, output.report.raw_oof_metrics.log_loss
                );
                println!(
                    "校准M3-v3 Brier={:.6} · LogLoss={:.6} · 截距={:.6} · 斜率={:.6}",
                    output.report.calibrated_oof_metrics.brier,
                    output.report.calibrated_oof_metrics.log_loss,
                    output.report.final_parameters.intercept,
                    output.report.final_parameters.slope
                );
                println!(
                    "候选={} · 阻断={}",
                    if output.report.accepted {
                        "已接受"
                    } else {
                        "已拒绝"
                    },
                    if output.report.blockers.is_empty() {
                        "无".to_string()
                    } else {
                        output.report.blockers.join(",")
                    }
                );
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Init {
                candidate_dir,
                source_v2_dir,
                output_dir,
            } => {
                let result = ten_minute_m2::initialize_m3_v3_future_oos(
                    &candidate_dir,
                    &source_v2_dir,
                    &output_dir,
                    &ten_minute_m2::M3V3FutureRequirements::default(),
                )?;
                print_m3_v3_future_status("已初始化", 0, &result.state, &result.report);
                println!("输出 {}", output_dir.display());
            }
            TenMinuteM3V3Command::Update { output_dir } => {
                let result = ten_minute_m2::update_m3_v3_future_oos(&output_dir)?;
                print_m3_v3_future_status(
                    "已更新",
                    result.added_events,
                    &result.state,
                    &result.report,
                );
            }
            TenMinuteM3V3Command::Status { output_dir } => {
                let state = ten_minute_m2::load_m3_v3_future_state(&output_dir)?;
                let report = ten_minute_m2::load_m3_v3_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity.identity_sha256 == report.identity_sha256,
                    "M3 v3 future state/report identity mismatch"
                );
                print_m3_v3_future_status("状态", 0, &state, &report);
            }
        },
    }
    Ok(())
}

pub(super) fn dispatch_m4(command: TenMinuteM4Command) -> anyhow::Result<()> {
    match command {
        TenMinuteM4Command::Oos { command } => match command {
            TenMinuteM4OosCommand::Init {
                source_dir,
                model,
                output_dir,
            } => {
                let identity =
                    ten_minute_m4::initialize_m4_future_oos(&source_dir, &model, &output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
            TenMinuteM4OosCommand::Update { output_dir } => {
                let result = ten_minute_m4::update_m4_future_oos(&output_dir)?;
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                print_m4_future_oos_status(
                    &identity,
                    &result.state,
                    &result.report,
                    result.added_predictions,
                    result.newly_settled,
                    &output_dir,
                );
            }
            TenMinuteM4OosCommand::Status { output_dir } => {
                let identity = ten_minute_m4::load_m4_future_identity(&output_dir)?;
                let state = ten_minute_m4::load_m4_future_state(&output_dir)?;
                let report = ten_minute_m4::load_m4_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == identity.identity_sha256
                        && report.identity_sha256 == identity.identity_sha256,
                    "M4 future OOS identity/state/report mismatch"
                );
                print_m4_future_oos_status(&identity, &state, &report, 0, 0, &output_dir);
            }
        },
        TenMinuteM4Command::Recover {
            markouts,
            microstructure,
            future_oos_events,
            m2_models_dir,
            output_dir,
        } => {
            let frozen_models = ten_minute_m2::M2Candidate::ALL
                .into_iter()
                .map(|candidate| m2_models_dir.join(format!("{}.json", candidate.name())))
                .collect();
            let artifacts = ten_minute_m4::build_m4_recovery_artifacts(
                &ten_minute_m4::M4RecoverySources {
                    markouts,
                    microstructure_archives: microstructure,
                    future_oos_events,
                    frozen_models,
                },
                &output_dir,
                &ten_minute_m4::M4RecoveryArtifactConfig::default(),
            )?;
            print_m4_recovery_status(&artifacts, None, &output_dir);
        }
        TenMinuteM4Command::RecoveryStatus { output_dir } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&output_dir)?;
            let training = if output_dir
                .join(ten_minute_m4::M4_RECOVERY_TRAINING_COMPARISON_FILE)
                .is_file()
            {
                Some(ten_minute_m4::load_m4_recovery_training_comparison(
                    &output_dir,
                )?)
            } else {
                None
            };
            print_m4_recovery_status(&artifacts, training.as_ref(), &output_dir);
        }
        TenMinuteM4Command::TrainRecovered {
            recovery_dir,
            holdout_events,
        } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&recovery_dir)?;
            let config = ten_minute_m4::M4RecoveryTrainingConfig {
                training: ten_minute_m4::M4TrainingConfig {
                    holdout_events,
                    ..ten_minute_m4::M4TrainingConfig::default()
                },
                reconstruction_weight_grid: vec![0.25, 0.50, 0.75],
            };
            let comparison =
                ten_minute_m4::train_m4_recovery_comparison(&artifacts.ledger, &config)?;
            let datasets = ten_minute_m4::materialize_m4_recovery_datasets(
                &artifacts.ledger,
                comparison.selected_reconstruction_weight,
            )?;
            ten_minute_m4::persist_m4_recovery_datasets(&recovery_dir, &datasets)?;
            ten_minute_m4::persist_m4_recovery_training_comparison(&recovery_dir, &comparison)?;
            print_m4_recovery_status(&artifacts, Some(&comparison), &recovery_dir);
        }
        TenMinuteM4Command::TrainDualHead {
            recovery_dir,
            holdout_events,
        } => {
            let artifacts = ten_minute_m4::load_m4_recovery_artifacts(&recovery_dir)?;
            let comparison = ten_minute_m4::train_m4_dual_head_recovery_comparison(
                &artifacts.ledger,
                &ten_minute_m4::M4DualHeadTrainingConfig {
                    training: ten_minute_m4::M4TrainingConfig {
                        holdout_events,
                        ..ten_minute_m4::M4TrainingConfig::default()
                    },
                    m2_recovery_weight_grid: vec![0.0, 0.10, 0.25],
                    m3_recovery_weight_grid: vec![0.10, 0.25, 0.50],
                },
            )?;
            ten_minute_m4::persist_m4_dual_head_training_outputs(
                &recovery_dir,
                &artifacts.ledger,
                &comparison,
            )?;
            print_m4_dual_head_status(&comparison, &recovery_dir);
        }
        TenMinuteM4Command::DualHeadStatus { output_dir } => {
            let comparison = ten_minute_m4::load_m4_dual_head_training_comparison(&output_dir)?;
            print_m4_dual_head_status(&comparison, &output_dir);
        }
        TenMinuteM4Command::Train {
            markouts,
            microstructure,
            m2_models_dir,
            v3_candidate,
            output_dir,
            holdout_events,
        } => {
            let dataset = ten_minute_m4::build_m4_dataset_from_sources(
                &markouts,
                &microstructure,
                &output_dir,
                &ten_minute_m4::M4DatasetConfig::default(),
            )?;
            let training_config = ten_minute_m4::M4TrainingConfig {
                holdout_events,
                ..ten_minute_m4::M4TrainingConfig::default()
            };
            let preflight_blockers =
                ten_minute_m4::m4_preflight_blockers(&dataset, &training_config)?;
            if !preflight_blockers.is_empty() {
                let rejection = ten_minute_m4::persist_m4_preflight_rejection(
                    &output_dir,
                    &dataset,
                    &training_config,
                    preflight_blockers,
                )?;
                print_m4_preflight_rejection(&rejection, &output_dir);
                return Ok(());
            }
            let training = ten_minute_m4::train_m4_development(&dataset, &training_config)?;
            let baselines = ten_minute_m4::load_m4_frozen_baselines(&m2_models_dir, &v3_candidate)?;
            let evaluation = ten_minute_m4::evaluate_m4_holdout(
                &dataset,
                &training,
                &baselines,
                &ten_minute_m4::M4ReleaseRequirements::default(),
            )?;
            ten_minute_m4::persist_m4_evaluation(&output_dir, &evaluation)?;
            print_m4_report(&evaluation.report, &output_dir);
        }
        TenMinuteM4Command::Status { output_dir } => {
            let report_path = output_dir.join(ten_minute_m4::M4_TRAINING_REPORT_FILE);
            let report = match ten_minute_m4::load_m4_training_report(&report_path) {
                Ok(report) => report,
                Err(_) => {
                    let rejection = ten_minute_m4::load_m4_preflight_rejection(&report_path)?;
                    print_m4_preflight_rejection(&rejection, &output_dir);
                    return Ok(());
                }
            };
            let candidate_exists = output_dir.join(ten_minute_m4::M4_CANDIDATE_FILE).is_file();
            anyhow::ensure!(
                candidate_exists == report.candidate_created,
                "M4 report and candidate file state do not match"
            );
            print_m4_report(&report, &output_dir);
        }
        TenMinuteM4Command::PhaseStructure {
            dataset,
            output_dir,
        } => {
            let bytes = fs::read(&dataset)
                .with_context(|| format!("failed to read M4 dataset {}", dataset.display()))?;
            let dataset: ten_minute_m4::M4Dataset = serde_json::from_slice(&bytes)
                .with_context(|| format!("invalid M4 dataset {}", dataset.display()))?;
            ten_minute_m4::validate_m4_dataset(&dataset)?;
            let comparison = ten_minute_m4::compare_m4_phase_structures(
                &dataset,
                &ten_minute_m4::M4TrainingConfig::default(),
            )?;
            let report =
                ten_minute_m4::persist_m4_phase_structure_report(&output_dir, &comparison)?;
            print_m4_phase_structure_report(&report, &output_dir);
        }
        TenMinuteM4Command::PhaseStructureStatus { output_dir } => {
            let report = ten_minute_m4::load_m4_phase_structure_report(
                &output_dir.join(ten_minute_m4::M4_PHASE_STRUCTURE_REPORT_FILE),
            )?;
            print_m4_phase_structure_report(&report, &output_dir);
        }
    }
    Ok(())
}

fn print_m4_future_oos_status(
    identity: &ten_minute_m4::M4FutureOosIdentity,
    state: &ten_minute_m4::M4FutureOosState,
    report: &ten_minute_m4::M4FutureOosReport,
    added_predictions: usize,
    newly_settled: usize,
    output_dir: &Path,
) {
    println!("M4 固定十分钟 Future OOS · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "协议={} · OOS起点={} · 模型={} · 源身份={}",
        identity.target_protocol,
        identity.oos_start_ms,
        identity.model_artifact_sha256,
        identity.source_identity_sha256,
    );
    println!(
        "预测行={} · 已结算={} · 待结算={} · 完整双阶段事件={} · 本次新增={} · 本次结算={}",
        state.prediction_rows,
        state.settled_rows,
        state.pending_rows,
        report.paired_settled_events,
        added_predictions,
        newly_settled,
    );
    if let Some(diagnostics) = &report.diagnostics {
        print_m4_future_oos_metrics("整体", &diagnostics.overall);
        if let Some(metrics) = &diagnostics.m2 {
            print_m4_future_oos_metrics("M2头", metrics);
        }
        if let Some(metrics) = &diagnostics.m3 {
            print_m4_future_oos_metrics("M3头", metrics);
        }
    } else {
        println!("概率指标=等待启动后的真实结算样本");
    }
    println!(
        "阻断={} · 输出={}",
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(",")
        },
        output_dir.display(),
    );
}

fn print_m4_future_oos_metrics(label: &str, metrics: &ten_minute_m4::M4ProbabilityMetrics) {
    println!(
        "{label} · n={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6} · 高置信权重={:.1} · 高置信错判={}",
        metrics.row_count,
        metrics.brier,
        metrics.log_loss,
        metrics.auc,
        metrics.ece,
        metrics.high_confidence_event_weight,
        metrics.high_confidence_error_rate.map_or_else(
            || "N/A".to_string(),
            |value| format!("{:.1}%", value * 100.0)
        ),
    );
}

fn print_m4_dual_head_status(
    report: &ten_minute_m4::M4DualHeadTrainingComparison,
    output_dir: &Path,
) {
    println!("M4 双阶段概率头 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!("M2头=Z+60秒动量 · M3头=距离结算线 · 参数与归一化完全隔离");
    println!(
        "恢复权重 M2={:.2} / M3={:.2} · 精确留出事件={} · 恢复训练 M2行={} / M3行={} · 边界后排除事件={}",
        report.selected_m2_recovery_weight,
        report.selected_m3_recovery_weight,
        report.holdout_event_ids.len(),
        report.recovered_m2_training_rows,
        report.recovered_m3_training_rows,
        report.excluded_post_boundary_recovered_events.len()
    );
    print_m4_dual_head_metrics("仅精确", &report.exact_holdout);
    print_m4_dual_head_metrics("精确+恢复", &report.blended_holdout);
    println!(
        "发布阻断={}",
        if report.blockers.is_empty() {
            "研究比较通过；仍未创建可执行候选".to_string()
        } else {
            report.blockers.join(",")
        }
    );
    println!("产物目录={}", output_dir.display());
}

fn print_m4_dual_head_metrics(label: &str, diagnostics: &ten_minute_m4::M4ProbabilityDiagnostics) {
    println!(
        "{label} 总体 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        diagnostics.overall.brier,
        diagnostics.overall.log_loss,
        diagnostics.overall.ece,
        diagnostics.overall.auc
    );
    if let Some(m2) = &diagnostics.m2 {
        println!(
            "{label} M2 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            m2.brier, m2.log_loss, m2.ece, m2.auc
        );
    }
    if let Some(m3) = &diagnostics.m3 {
        println!(
            "{label} M3 · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            m3.brier, m3.log_loss, m3.ece, m3.auc
        );
    }
}

fn print_m4_recovery_status(
    artifacts: &ten_minute_m4::M4RecoveryArtifacts,
    training: Option<&ten_minute_m4::M4RecoveryTrainingComparison>,
    output_dir: &Path,
) {
    let audit = &artifacts.ledger.audit;
    println!("M4 分层恢复 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "事件={} · 事件阶段={} = 精确{} + 重建{} + 部分{} + 拒绝{} · 可训练阶段={}",
        audit.known_events,
        audit.known_event_phases,
        audit.exact_event_phases,
        audit.reconstructed_event_phases,
        audit.partial_event_phases,
        audit.rejected_event_phases,
        audit.trainable_event_phases,
    );
    println!(
        "重复输入={} · 拒绝事件={} · 缺失可选源={}",
        audit.duplicate_input_rows,
        audit.rejected_events,
        artifacts.manifest.missing_optional_sources.len()
    );
    for (candidate, summary) in &artifacts.manifest.legacy_training_summaries {
        println!(
            "旧训练摘要 {candidate} · 事件={} · 行={} · 无事件ID · 未纳入恢复训练",
            summary.independent_events, summary.rows
        );
    }
    println!("审计目录={}", output_dir.display());
    match training {
        Some(report) => {
            println!(
                "恢复权重={:.2} · 严格精确留出={} · 排除边界后重建事件={}",
                report.selected_reconstruction_weight,
                report.holdout_event_ids.len(),
                report.excluded_post_boundary_reconstructed_events.len()
            );
            println!(
                "精确模型留出 Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
                report.exact_holdout.overall.brier,
                report.exact_holdout.overall.log_loss,
                report.exact_holdout.overall.ece,
                report.exact_holdout.overall.auc
            );
            println!(
                "融合模型留出 Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
                report.blended_holdout.overall.brier,
                report.blended_holdout.overall.log_loss,
                report.blended_holdout.overall.ece,
                report.blended_holdout.overall.auc
            );
            println!(
                "发布阻断={}",
                if report.blockers.is_empty() {
                    "仍为研究模型（未创建候选）".to_string()
                } else {
                    report.blockers.join(",")
                }
            );
        }
        None => println!("训练状态=尚未启动（先完成恢复对账）"),
    }
}

fn print_m4_phase_structure_report(
    report: &ten_minute_m4::M4PhaseStructureDevelopmentReport,
    output_dir: &Path,
) {
    println!("M4 阶段结构开发 OOF · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "开发事件={} · 封存留出={} · OOF事件={} · 行={} · 折={}",
        report.development_events,
        report.holdout_events,
        report.oof_independent_events,
        report.oof_rows,
        report.fold_count
    );
    println!(
        "incumbent_full · L2={:.3} · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.incumbent_selected_l2,
        report.incumbent_diagnostics.overall.brier,
        report.incumbent_diagnostics.overall.log_loss,
        report.incumbent_diagnostics.overall.ece,
        report.incumbent_diagnostics.overall.auc
    );
    for result in &report.results {
        println!(
            "{} · L2={:.3} · Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
            result.structure.name(),
            result.selected_l2,
            result.diagnostics.overall.brier,
            result.diagnostics.overall.log_loss,
            result.diagnostics.overall.ece,
            result.diagnostics.overall.auc
        );
    }
    println!(
        "开发胜者={} · 非最终OOS结论",
        report.development_winner.name()
    );
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_PHASE_STRUCTURE_REPORT_FILE)
            .display()
    );
}

fn print_m4_preflight_rejection(report: &ten_minute_m4::M4PreflightRejection, output_dir: &Path) {
    println!("M4 统一概率模型 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "预检拒绝 · 有效事件={} · 所需事件={} · 行={}",
        report.independent_events, report.required_events, report.rows
    );
    println!("阻断={}", report.blockers.join(","));
    println!("候选=未生成");
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_TRAINING_REPORT_FILE)
            .display()
    );
}

fn print_m4_report(report: &ten_minute_m4::M4TrainingReport, output_dir: &Path) {
    println!("M4 统一概率模型 · 研究专用 · 不可执行 · actionable=false");
    println!(
        "开发事件={} · 封存留出={} · 行={} · L2={:.3}",
        report.development_events, report.holdout_events, report.holdout_rows, report.selected_l2
    );
    println!(
        "M4      Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.m4.overall.brier,
        report.m4.overall.log_loss,
        report.m4.overall.ece,
        report.m4.overall.auc
    );
    println!(
        "主基线  Brier={:.6} · LogLoss={:.6} · ECE={:.6} · AUC={:.6}",
        report.primary.overall.brier,
        report.primary.overall.log_loss,
        report.primary.overall.ece,
        report.primary.overall.auc
    );
    if let (Some(m4_m2), Some(primary_m2), Some(m4_m3), Some(primary_m3)) = (
        report.m4.m2.as_ref(),
        report.primary.m2.as_ref(),
        report.m4.m3.as_ref(),
        report.primary.m3.as_ref(),
    ) {
        println!(
            "阶段差异  M2 Brier={:+.6} · M3 Brier={:+.6}",
            m4_m2.brier - primary_m2.brier,
            m4_m3.brier - primary_m3.brier
        );
    }
    println!(
        "门禁={} · 候选={}",
        if report.blockers.is_empty() {
            "通过".to_string()
        } else {
            report.blockers.join(",")
        },
        if report.candidate_created {
            "已生成"
        } else {
            "未生成"
        }
    );
    println!(
        "报告 {}",
        output_dir
            .join(ten_minute_m4::M4_TRAINING_REPORT_FILE)
            .display()
    );
    println!(
        "可靠性 {}",
        output_dir
            .join(ten_minute_m4::M4_RELIABILITY_FILE)
            .display()
    );
    println!(
        "候选 {}",
        output_dir.join(ten_minute_m4::M4_CANDIDATE_FILE).display()
    );
}

pub(super) fn dispatch_path_risk(command: TenMinutePathRiskCommand) -> anyhow::Result<()> {
    match command {
        TenMinutePathRiskCommand::Train {
            markouts,
            microstructure,
            output_dir,
            min_windows_per_phase,
            optimization_iterations,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_model(
                &dataset,
                &ten_minute_path_risk::PathRiskTrainingConfig {
                    min_windows_per_phase,
                    optimization_iterations,
                    ..ten_minute_path_risk::PathRiskTrainingConfig::default()
                },
            )?;
            let artifact_path = output_dir.join("path_risk_v1.json");
            ten_minute_path_risk::persist_path_risk_artifact_atomic(&artifact_path, &output)?;
            write_path_risk_json_atomic(
                &output_dir.join("dataset_manifest_v1.json"),
                &dataset.manifest,
            )?;
            write_path_risk_json_atomic(
                &output_dir.join("training_report_v1.json"),
                &output.report,
            )?;
            print_path_risk_training_status(&output);
            println!("模型 {}", artifact_path.display());
        }
        TenMinutePathRiskCommand::L2Sweep {
            markouts,
            microstructure,
            output_dir,
            l2,
            min_windows_per_phase,
            optimization_iterations,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk L2 output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_l2_sweep(
                &dataset,
                &l2,
                &ten_minute_path_risk::PathRiskTrainingConfig {
                    min_windows_per_phase,
                    optimization_iterations,
                    ..ten_minute_path_risk::PathRiskTrainingConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_risk_l2_sweep_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_risk_l2_sweep(&output);
            println!("扫描目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::StructuralSweep {
            markouts,
            microstructure,
            output_dir,
            min_training_windows,
            requested_folds,
            optimization_iterations,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "PathRisk structural output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_risk_structural_sweep(
                &dataset,
                &ten_minute_path_risk::PathRiskStructuralTrainingConfig {
                    min_training_windows,
                    requested_folds,
                    optimization_iterations,
                    l2,
                    min_aggregate_improvement,
                    max_coverage_error,
                    ..ten_minute_path_risk::PathRiskStructuralTrainingConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_risk_structural_sweep_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_risk_structural_sweep(&output);
            println!("训练目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::CalibrateShape {
            markouts,
            microstructure,
            output_dir,
            min_training_windows,
            requested_folds,
            outer_embargo_windows,
            calibration_fraction,
            min_calibration_windows,
            calibration_embargo_windows,
            optimization_iterations,
            l2,
            min_aggregate_improvement,
            max_coverage_error,
            max_raw_regression,
            max_path_gap_ms,
            max_snapshot_age_ms,
        } => {
            anyhow::ensure!(markouts.is_file(), "PathRisk markout source is missing");
            anyhow::ensure!(
                microstructure.is_file(),
                "PathRisk microstructure source is missing"
            );
            anyhow::ensure!(
                output_dir != markouts && output_dir != microstructure,
                "Path-Shape calibration output directory must differ from every input path"
            );
            let dataset = ten_minute_path_risk::build_path_risk_dataset(
                &markouts,
                &microstructure,
                &ten_minute_path_risk::PathRiskDatasetConfig {
                    max_path_gap_ms,
                    max_snapshot_age_ms,
                    ..ten_minute_path_risk::PathRiskDatasetConfig::default()
                },
            )?;
            let output = ten_minute_path_risk::train_path_shape_calibration(
                &dataset,
                &ten_minute_path_risk::PathShapeCalibrationConfig {
                    min_training_windows,
                    requested_folds,
                    outer_embargo_windows,
                    calibration_fraction,
                    min_calibration_windows,
                    calibration_embargo_windows,
                    optimization_iterations,
                    l2,
                    min_aggregate_improvement,
                    max_coverage_error,
                    max_raw_regression,
                    ..ten_minute_path_risk::PathShapeCalibrationConfig::default()
                },
            )?;
            ten_minute_path_risk::persist_path_shape_calibration_atomic(
                &output_dir,
                &dataset.manifest,
                &output,
            )?;
            print_path_shape_calibration(&output);
            println!("训练目录 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::Status { artifact } => {
            let output = ten_minute_path_risk::load_path_risk_artifact(&artifact)?;
            print_path_risk_training_status(&output);
            println!("模型 {}", artifact.display());
        }
        TenMinutePathRiskCommand::Oos { command } => match command {
            TenMinutePathRiskOosCommand::Init {
                artifact,
                samples,
                markouts,
                microstructure,
                output_dir,
            } => {
                let result = ten_minute_path_risk::initialize_path_risk_future_oos(
                    &output_dir,
                    &artifact,
                    &samples,
                    &markouts,
                    &microstructure,
                    &ten_minute_path_risk::PathRiskFutureConfig::default(),
                )?;
                print_path_risk_oos_status("已初始化", &result);
                println!("运行目录 {}", output_dir.display());
            }
            TenMinutePathRiskOosCommand::InitStructural {
                candidate,
                samples,
                markouts,
                microstructure,
                output_dir,
            } => {
                let result = ten_minute_path_risk::initialize_path_risk_structural_future_oos(
                    &output_dir,
                    &candidate,
                    &samples,
                    &markouts,
                    &microstructure,
                    &ten_minute_path_risk::PathRiskFutureConfig::default(),
                )?;
                print_path_risk_oos_status("Path-Shape 已初始化", &result);
                println!("运行目录 {}", output_dir.display());
            }
            TenMinutePathRiskOosCommand::Update { output_dir } => {
                let result = ten_minute_path_risk::update_path_risk_future_oos(&output_dir)?;
                print_path_risk_oos_status("已更新", &result);
            }
            TenMinutePathRiskOosCommand::Status { output_dir } => {
                let state = ten_minute_path_risk::load_path_risk_runtime_state(&output_dir)?;
                let report = ten_minute_path_risk::load_path_risk_oos_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == report.identity_sha256,
                    "PathRisk runtime state/report identity mismatch"
                );
                print_path_risk_oos_status(
                    "状态",
                    &ten_minute_path_risk::PathRiskFutureUpdateResult {
                        state,
                        report,
                        added_predictions: 0,
                        added_settlements: 0,
                    },
                );
            }
        },
    }
    Ok(())
}

fn print_path_risk_l2_sweep(output: &ten_minute_path_risk::PathRiskL2SweepOutput) {
    println!("[PathRisk L2扫描] 历史预训练 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "sweep={} · 截止={} · 候选={}",
        output.sweep_id,
        output.dataset_cutoff_ms,
        output.candidates.len()
    );
    for candidate in &output.candidates {
        for report in &candidate.output.report.phase_reports {
            let phase = match report.phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            let improvement = (report.baseline_pinball_loss - report.holdout_pinball_loss)
                / report.baseline_pinball_loss
                * 100.0;
            println!(
                "L2={:.3} · {phase} · Pinball={:.6} · 基线={:.6} · 改善={:+.3}% · 覆盖={:.1}%/{:.1}%/{:.1}% · 首次路径LogLoss={:.6}/{:.6} · 阻断={}",
                candidate.l2,
                report.holdout_pinball_loss,
                report.baseline_pinball_loss,
                improvement,
                report.p50_coverage * 100.0,
                report.p80_coverage * 100.0,
                report.p95_coverage * 100.0,
                report.first_side_log_loss,
                report.baseline_first_side_log_loss,
                if report.blockers.is_empty() {
                    "none".to_string()
                } else {
                    report.blockers.join(",")
                },
            );
        }
    }
    for comparison in &output.pairwise_differences {
        let left = output
            .candidates
            .iter()
            .find(|candidate| candidate.candidate_id == comparison.left_candidate_id)
            .map(|candidate| candidate.l2)
            .unwrap_or_default();
        let right = output
            .candidates
            .iter()
            .find(|candidate| candidate.candidate_id == comparison.right_candidate_id)
            .map(|candidate| candidate.l2)
            .unwrap_or_default();
        let phase = match comparison.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "候选差异 L2={left:.3}↔{right:.3} · {phase} · 平均绝对分位差={:.6}bps · n={}",
            comparison.mean_absolute_excursion_quantile_difference_bps, comparison.holdout_rows,
        );
    }
}

fn print_path_risk_structural_sweep(output: &ten_minute_path_risk::PathRiskStructuralSweepOutput) {
    println!(
        "[PathRisk 结构训练] 固定十分钟剩余路径 · 纯路径 · RESEARCH ONLY · NO TRADE · actionable=false"
    );
    println!(
        "sweep={} · 截止={} · L2={:.3} · 折叠={} · 候选={}",
        output.sweep_id,
        output.dataset_cutoff_ms,
        output.l2,
        output.requested_folds,
        output.candidates.len()
    );
    for candidate in &output.candidates {
        let label = match candidate.kind {
            ten_minute_path_risk::PathRiskVariantKind::Stable => "Path-Stable",
            ten_minute_path_risk::PathRiskVariantKind::Shape => "Path-Shape",
            ten_minute_path_risk::PathRiskVariantKind::Pooled => "Path-Pooled",
        };
        let improving_folds = candidate
            .fold_reports
            .iter()
            .filter(|fold| fold.improves_over_baseline)
            .count();
        println!(
            "[{label}] 状态={:?} · 改善折叠={improving_folds}/{} · 阻断={}",
            candidate.model.state,
            candidate.fold_reports.len(),
            if candidate.blockers.is_empty() {
                "none".to_string()
            } else {
                candidate.blockers.join(",")
            }
        );
        for phase in ten_minute_path_risk::PathRiskPhase::ALL {
            let reports = candidate
                .fold_reports
                .iter()
                .flat_map(|fold| &fold.phase_reports)
                .filter(|report| report.phase == phase)
                .collect::<Vec<_>>();
            let count = reports.len() as f64;
            let mean = |value: fn(&ten_minute_path_risk::PathRiskStructuralPhaseReport) -> f64| {
                reports.iter().map(|report| value(report)).sum::<f64>() / count
            };
            let loss = mean(|report| report.holdout_pinball_loss);
            let baseline = mean(|report| report.baseline_pinball_loss);
            let improvement = if baseline > 0.0 {
                (baseline - loss) / baseline * 100.0
            } else {
                0.0
            };
            let phase_label = match phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            println!(
                "  {phase_label} · Pinball={loss:.6} · 基线={baseline:.6} · 改善={improvement:+.3}% · 覆盖={:.1}%/{:.1}%/{:.1}% · 覆盖误差={:.2}%",
                mean(|report| report.p50_coverage) * 100.0,
                mean(|report| report.p80_coverage) * 100.0,
                mean(|report| report.p95_coverage) * 100.0,
                mean(|report| report.coverage_error) * 100.0,
            );
        }
    }
}

fn print_path_shape_calibration(output: &ten_minute_path_risk::PathShapeCalibrationOutput) {
    println!("[Path-Shape 校准] 固定十分钟剩余路径 · RESEARCH ONLY · NO TRADE · actionable=false");
    let folds = output.fold_reports.len() as f64;
    let raw = output
        .fold_reports
        .iter()
        .map(|fold| fold.raw_aggregate_pinball_loss)
        .sum::<f64>()
        / folds;
    let calibrated = output
        .fold_reports
        .iter()
        .map(|fold| fold.calibrated_aggregate_pinball_loss)
        .sum::<f64>()
        / folds;
    let baseline = output
        .fold_reports
        .iter()
        .map(|fold| fold.aggregate_baseline_pinball_loss)
        .sum::<f64>()
        / folds;
    let versus_baseline = relative_loss_improvement(calibrated, baseline);
    let versus_raw = relative_loss_improvement(calibrated, raw);
    println!(
        "整体 · 原始={raw:.6} · 校准={calibrated:.6} · 基线={baseline:.6} · 对基线={versus_baseline:+.3}% · 对原始={versus_raw:+.3}%"
    );
    for phase in ten_minute_path_risk::PathRiskPhase::ALL {
        let reports = output
            .fold_reports
            .iter()
            .flat_map(|fold| &fold.phase_reports)
            .filter(|report| report.phase == phase)
            .collect::<Vec<_>>();
        let count = reports.len() as f64;
        let mean = |value: fn(&ten_minute_path_risk::PathShapeCalibrationPhaseReport) -> f64| {
            reports.iter().map(|report| value(report)).sum::<f64>() / count
        };
        let maximum_coverage_error = reports
            .iter()
            .map(|report| report.calibrated_coverage_error)
            .fold(0.0_f64, f64::max);
        let phase_label = match phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase_label} · 原始={:.6} · 校准={:.6} · 基线={:.6} · 覆盖={:.1}%/{:.1}%/{:.1}% · 最大覆盖误差={:.2}%",
            mean(|report| report.raw_pinball_loss),
            mean(|report| report.calibrated_pinball_loss),
            mean(|report| report.baseline_pinball_loss),
            mean(|report| report.calibrated_p50_coverage) * 100.0,
            mean(|report| report.calibrated_p80_coverage) * 100.0,
            mean(|report| report.calibrated_p95_coverage) * 100.0,
            maximum_coverage_error * 100.0,
        );
    }
    let improving_folds = output
        .fold_reports
        .iter()
        .filter(|fold| fold.improves_over_baseline)
        .count();
    println!(
        "状态={:?} · 改善折叠={improving_folds}/{} · 阻断={}",
        output.state,
        output.fold_reports.len(),
        if output.blockers.is_empty() {
            "none".to_string()
        } else {
            output.blockers.join(",")
        }
    );
}

fn relative_loss_improvement(loss: f64, baseline: f64) -> f64 {
    if baseline > 0.0 {
        (baseline - loss) / baseline * 100.0
    } else {
        0.0
    }
}

fn print_path_risk_oos_status(
    label: &str,
    result: &ten_minute_path_risk::PathRiskFutureUpdateResult,
) {
    println!("[PathRisk OOS] {label} · 路径分布 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "窗口={} · 本次预测={} · 本次结算={} · 更新时间={}",
        result.report.independent_windows,
        result.added_predictions,
        result.added_settlements,
        result.state.updated_at_ms
    );
    for phase_report in &result.report.phase_reports {
        let phase = match phase_report.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase} · 路径预测={} · 路径结算={} · P50/P80/P95覆盖(上)={}/{}/{} · (下)={}/{}/{}",
            phase_report.predictions,
            phase_report.settlements,
            format_optional_percent(phase_report.upper_p50_coverage),
            format_optional_percent(phase_report.upper_p80_coverage),
            format_optional_percent(phase_report.upper_p95_coverage),
            format_optional_percent(phase_report.lower_p50_coverage),
            format_optional_percent(phase_report.lower_p80_coverage),
            format_optional_percent(phase_report.lower_p95_coverage),
        );
    }
    if let Some(event) = result.state.events.last() {
        println!(
            "当前窗口 {} · {}→{}",
            event.window_id, event.window_start_ms, event.target_settlement_ms
        );
        for phase in ten_minute_path_risk::PathRiskPhase::ALL {
            let phase_state = &event.phases[&phase];
            let label = match phase {
                ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
                ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
            };
            if let Some(prediction) = &phase_state.prediction {
                let path = &prediction.distribution;
                println!(
                    "[路径预测 {label}] 上行极值 P50/P80/P95={:.2}/{:.2}/{:.2}bps · 下行极值={:.2}/{:.2}/{:.2}bps · 首次显著路径 上/下/未触及={:.1}%/{:.1}%/{:.1}% · 状态={:?}",
                    path.upper_excursion.p50,
                    path.upper_excursion.p80,
                    path.upper_excursion.p95,
                    path.lower_excursion.p50,
                    path.lower_excursion.p80,
                    path.lower_excursion.p95,
                    path.first_upper_probability * 100.0,
                    path.first_lower_probability * 100.0,
                    path.neither_probability * 100.0,
                    phase_state.lifecycle,
                );
            } else {
                println!(
                    "[路径预测 {label}] WAIT · 计划={} · 状态={:?} · 原因={}",
                    phase_state.scheduled_observation_ms,
                    phase_state.lifecycle,
                    phase_state.reason.as_deref().unwrap_or("none")
                );
            }
            if let Some(settlement) = &phase_state.settlement {
                println!(
                    "[路径结算 {label}] 最大上行={:.2}bps@{}ms · 最大下行={:.2}bps@{}ms · 首次显著路径={}",
                    settlement.max_up_bps,
                    settlement.max_up_offset_ms,
                    settlement.max_down_bps,
                    settlement.max_down_offset_ms,
                    settlement.first_material_side,
                );
            }
        }
    }
}

fn format_optional_percent(value: Option<f64>) -> String {
    value.map_or_else(|| "--".into(), |value| format!("{:.1}%", value * 100.0))
}

fn print_path_risk_training_status(output: &ten_minute_path_risk::PathRiskTrainingOutput) {
    println!("[PathRisk] 路径分布模型 · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "artifact={} · 截止={} · 状态={:?}",
        output.artifact_id, output.model.training_cutoff_ms, output.model.state
    );
    for report in &output.report.phase_reports {
        let phase = match report.phase {
            ten_minute_path_risk::PathRiskPhase::Seconds120 => "120秒",
            ten_minute_path_risk::PathRiskPhase::Seconds180 => "180秒",
        };
        println!(
            "{phase} · 训练/选择/留出={}/{}/{} · 路径尺度={:.3}bps · Pinball={:.6} · 基线={:.6}",
            report.training_windows,
            report.selection_windows,
            report.holdout_windows,
            report.material_move_bps,
            report.holdout_pinball_loss,
            report.baseline_pinball_loss,
        );
        println!(
            "  覆盖 P50/P80/P95={:.1}%/{:.1}%/{:.1}% · 阻断={}",
            report.p50_coverage * 100.0,
            report.p80_coverage * 100.0,
            report.p95_coverage * 100.0,
            if report.blockers.is_empty() {
                "none".to_string()
            } else {
                report.blockers.join(",")
            }
        );
    }
}

fn write_path_risk_json_atomic<T: serde::Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    anyhow::ensure!(
        !path.exists(),
        "PathRisk output already exists: {}",
        path.display()
    );
    trading_infra::storage::atomic_json::write_pretty(path, value)
}

fn print_m2_live_status(label: &str, appended_rows: usize, state: &ten_minute_m2::M2LiveState) {
    println!("[M2/M3实时影子] {label} · RESEARCH ONLY · NO TRADE · actionable=false");
    println!(
        "事件={} · 更新时间={} · 本次终态行={}",
        state.events.len(),
        state.updated_at_ms,
        appended_rows
    );
    let Some(event) = state.events.last() else {
        println!("等待当前十分钟窗口");
        return;
    };
    println!(
        "窗口={} · 开始={} · 固定结算={}",
        event.event_cluster_id, event.window_start_ms, event.target_settlement_ms
    );
    for candidate in ten_minute_m2::M2Candidate::ALL {
        let candidate_state = &event.candidates[candidate.name()];
        if let Some(prediction) = &candidate_state.prediction {
            println!(
                "{} · P(UP)={:.6} · P(DOWN)={:.6} · 出数={} · 状态={:?}",
                candidate.name(),
                prediction.up_probability,
                prediction.down_probability,
                prediction.predicted_at_ms,
                candidate_state.lifecycle
            );
        } else {
            println!(
                "{} · WAIT · 计划={} · 状态={:?} · 原因={}",
                candidate.name(),
                candidate_state.scheduled_observation_ms,
                candidate_state.lifecycle,
                candidate_state.reason.as_deref().unwrap_or("none")
            );
        }
    }
}

fn print_m2_future_status(
    label: &str,
    frozen_cutoff_ms: i64,
    added_events: usize,
    report: &ten_minute_m2::M2FutureReport,
) {
    println!("[M2/M3未来OOS] {label} · 研究验证·不可执行");
    println!(
        "冻结截止={} · 正式未来OOS={} · 本次新增={}",
        frozen_cutoff_ms, report.independent_events, added_events
    );
    for candidate in ten_minute_m2::M2Candidate::ALL {
        let name = candidate.name();
        let Some(candidate_report) = report.candidates.get(name) else {
            println!("{name} · 报告缺失");
            continue;
        };
        if let Some(metrics) = &candidate_report.metrics {
            println!(
                "{name} · 样本={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
                candidate_report.events, metrics.brier, metrics.log_loss, metrics.auc, metrics.ece,
            );
        } else {
            println!("{name} · 样本=0 · 等待未来样本");
        }
        println!("  阻断={}", candidate_report.blockers.join(","));
    }
}

fn print_m3_v3_future_status(
    label: &str,
    added_events: usize,
    state: &ten_minute_m2::M3V3FutureState,
    report: &ten_minute_m2::M3V3FutureReport,
) {
    println!("[M3-v3校准] {label} · 成对未来OOS · 研究专用 · 不可执行");
    println!(
        "冻结开发截止={} · 正式未来OOS={} · 本次新增={} · 初步检查={}",
        state.identity.frozen_cutoff_ms,
        report.events,
        added_events,
        if report.initial_checkpoint_reached {
            "已达到"
        } else {
            "未达到"
        }
    );
    if let (Some(raw), Some(calibrated)) = (&report.raw_metrics, &report.calibrated_metrics) {
        println!(
            "原始M3-v2 · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
            raw.brier, raw.log_loss, raw.auc, raw.ece
        );
        println!(
            "校准M3-v3 · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6}",
            calibrated.brier, calibrated.log_loss, calibrated.auc, calibrated.ece
        );
        println!(
            "成对改善 · Brier={:.6} · LogLoss={:.6}",
            report.brier_improvement.unwrap_or_default(),
            report.log_loss_improvement.unwrap_or_default()
        );
    } else {
        println!("原始M3-v2 / 校准M3-v3 · 等待截止线之后的新结算样本");
    }
    println!(
        "阶段={:?} · 阻断={}",
        report.readiness,
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(",")
        }
    );
}
