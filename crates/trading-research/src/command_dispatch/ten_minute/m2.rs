use super::super::*;

pub fn dispatch_m2(command: TenMinuteM2Command) -> anyhow::Result<()> {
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
        TenMinuteM2Command::PretrainReconstructed {
            dataset,
            output_dir,
            seed,
        } => {
            anyhow::ensure!(
                dataset != output_dir,
                "reconstructed dataset and output directory must differ"
            );
            let input = ten_minute_m2::load_reconstructed_pretraining_rows(&dataset)?;
            let policy = ten_minute_m2::ReconstructedPretrainingPolicy {
                seed,
                ..ten_minute_m2::ReconstructedPretrainingPolicy::default()
            };
            let output = ten_minute_m2::pretrain_reconstructed_candidates(&input, &policy)?;
            trading_infra::storage::directory_publish::publish_new_directory(
                &output_dir,
                "reconstructed pretraining",
                "reconstructed pretraining",
                |staging| {
                    for candidate in &output.candidates {
                        ten_minute_m2::persist_m2_model_atomic(
                            &staging.join(format!("{}.json", candidate.model.candidate.name())),
                            &candidate.model,
                        )?;
                    }
                    ten_minute_m2::persist_m2_report_atomic(
                        &staging.join("training_report.json"),
                        &output,
                    )?;
                    ten_minute_m2::persist_m2_report_atomic(
                        &staging.join("pretraining_manifest.json"),
                        &serde_json::json!({
                            "schema_version": output.schema_version,
                            "source_path": output.source_path,
                            "source_sha256": output.source_sha256,
                            "source_quality": output.source_quality,
                            "independent_events": output.independent_events,
                            "rows": output.rows,
                            "policy": output.policy,
                            "future_oos_read": false,
                            "actionable": false,
                        }),
                    )?;
                    Ok(())
                },
            )?;
            println!("M2/M3 历史重建预训练 · 研究专用 · 不可执行");
            println!(
                "事件={} · 行={} · 来源质量={} · Future OOS=未读取",
                output.independent_events, output.rows, output.source_quality
            );
            for candidate in &output.candidates {
                let metrics = &candidate.report.walk_forward_metrics;
                println!(
                    "{} · WF事件={} · Brier={:.6} · LogLoss={:.6} · AUC={:.6} · ECE={:.6} · L2={:.3}",
                    candidate.model.candidate.name(),
                    metrics.events,
                    metrics.brier,
                    metrics.log_loss,
                    metrics.auc,
                    metrics.ece,
                    candidate.report.selected_l2,
                );
            }
            println!("输出 {}", output_dir.display());
        }
        TenMinuteM2Command::RebuildProbability {
            dataset,
            current_models_dir,
            transfer_ledger,
            output_dir,
        } => {
            anyhow::ensure!(dataset.is_file(), "probability rebuild dataset is missing");
            anyhow::ensure!(
                current_models_dir.is_dir(),
                "probability rebuild current model directory is missing"
            );
            anyhow::ensure!(
                transfer_ledger.is_file(),
                "probability rebuild transfer ledger is missing"
            );
            let input = ten_minute_m2::load_reconstructed_pretraining_rows(&dataset)?;
            let output = ten_minute_m2::run_probability_rebuild(
                &input,
                &current_models_dir,
                &transfer_ledger,
                &ten_minute_m2::ProbabilityRebuildValidationConfig::default(),
                &ten_minute_m2::ProbabilityRebuildGateThresholds::default(),
            )?;
            trading_infra::storage::directory_publish::publish_new_directory(
                &output_dir,
                "M2 M3 probability rebuild",
                "M2 M3 probability rebuild",
                |staging| {
                    for (phase, artifact) in &output.artifacts {
                        trading_infra::storage::atomic_json::write_pretty_durable(
                            &staging.join(format!("{phase}_probability_rebuild_v1.json")),
                            artifact,
                        )?;
                    }
                    for (phase, validation) in &output.validations {
                        trading_infra::storage::atomic_json::write_pretty_durable(
                            &staging.join(format!("{phase}_validation_report_v1.json")),
                            &validation.report,
                        )?;
                    }
                    ten_minute_m2::persist_probability_rebuild_report_atomic(
                        &staging.join("probability_rebuild_report_v1.json"),
                        &output.report,
                    )
                },
            )?;
            println!("M2/M3 概率重做 · 严格时间留出 · RESEARCH ONLY / NO TRADE");
            println!("源哈希={}", output.report.source_sha256);
            for (phase, decision) in &output.report.phases {
                let current = &decision.evidence.current;
                let challenger = &decision.evidence.challenger;
                println!(
                    "{} 旧结构 Brier={:.6} LogLoss={:.6} AUC={:.6} ECE={:.6}",
                    phase, current.brier, current.log_loss, current.auc, current.ece
                );
                println!(
                    "{} 新结构 Brier={:.6} LogLoss={:.6} AUC={:.6} ECE={:.6}",
                    phase, challenger.brier, challenger.log_loss, challenger.auc, challenger.ece
                );
                println!(
                    "{} 验收={} · 阻断={}",
                    phase,
                    if decision.accepted {
                        "通过"
                    } else {
                        "拒绝"
                    },
                    if decision.blockers.is_empty() {
                        "无".to_string()
                    } else {
                        decision.blockers.join(",")
                    }
                );
            }
            println!("输出 {}", output_dir.display());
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
                candidates,
                output_dir,
            } => {
                anyhow::ensure!(markouts.is_file(), "M2 OOS markout source is missing");
                anyhow::ensure!(
                    microstructure.is_file(),
                    "M2 OOS microstructure source is missing"
                );
                let models = candidates
                    .iter()
                    .map(|candidate| parse_m2_candidate(candidate))
                    .map(|candidate| {
                        ten_minute_m2::load_m2_model(
                            &models_dir.join(format!("{}.json", candidate?.name())),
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
    for candidate in ten_minute_m2::M2Candidate::ALL
        .into_iter()
        .filter(|candidate| event.candidates.contains_key(candidate.name()))
    {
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

fn parse_m2_candidate(value: &str) -> anyhow::Result<ten_minute_m2::M2Candidate> {
    match value {
        "m2_z_only.v2" => Ok(ten_minute_m2::M2Candidate::M2ZOnly),
        "m2_z_momentum.v2" => Ok(ten_minute_m2::M2Candidate::M2ZMomentum),
        "m3_distance_shadow.v2" => Ok(ten_minute_m2::M2Candidate::M3DistanceShadow),
        _ => anyhow::bail!("unsupported M2 OOS candidate: {value}"),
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
    for candidate in ten_minute_m2::M2Candidate::ALL
        .into_iter()
        .filter(|candidate| report.candidates.contains_key(candidate.name()))
    {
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
