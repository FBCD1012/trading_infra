use super::super::*;

pub(in crate::dispatch) fn dispatch_m4(command: TenMinuteM4Command) -> anyhow::Result<()> {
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
