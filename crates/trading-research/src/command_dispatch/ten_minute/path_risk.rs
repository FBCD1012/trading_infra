use super::super::*;

pub fn dispatch_path_risk(command: TenMinutePathRiskCommand) -> anyhow::Result<()> {
    match command {
        TenMinutePathRiskCommand::PretrainV2Volatility {
            dataset,
            manifest,
            v1_artifact,
            output_dir,
            scale_iterations,
            quantile_iterations,
            embargo_windows,
            minimum_leaf_rows,
        } => {
            anyhow::ensure!(dataset.is_file(), "Path Risk V2 dataset is missing");
            anyhow::ensure!(manifest.is_file(), "Path Risk V2 manifest is missing");
            anyhow::ensure!(v1_artifact.is_file(), "Path Risk V1 artifact is missing");
            anyhow::ensure!(
                !output_dir.exists(),
                "Path Risk V2 output already exists: {}",
                output_dir.display()
            );
            let loaded =
                ten_minute_path_risk_v2::load_path_risk_v2_historical_dataset(&dataset, &manifest)?;
            let v1 = ten_minute_path_risk::load_path_risk_artifact(&v1_artifact)?;
            let output = ten_minute_path_risk_v2::train_v2_volatility_head(
                &loaded,
                Some(&v1),
                &ten_minute_path_risk_v2::V2VolatilityTrainingConfig {
                    scale_iterations,
                    quantile_iterations,
                    embargo_windows,
                    minimum_leaf_rows,
                    ..ten_minute_path_risk_v2::V2VolatilityTrainingConfig::default()
                },
            )?;
            let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent)?;
            let name = output_dir
                .file_name()
                .and_then(|value| value.to_str())
                .context("Path Risk V2 output name is invalid")?;
            let staging = parent.join(format!(".{name}.staging-{}", std::process::id()));
            anyhow::ensure!(!staging.exists(), "Path Risk V2 staging exists");
            fs::create_dir(&staging)?;
            let persist_result = (|| -> anyhow::Result<()> {
                for (path, bytes) in [
                    (
                        staging.join("path_risk_v2_volatility_head_v1.json"),
                        serde_json::to_vec_pretty(&output)?,
                    ),
                    (
                        staging.join("training_report_v1.json"),
                        serde_json::to_vec_pretty(&output.report)?,
                    ),
                    (
                        staging.join("path_risk_v2_coverage_calibration_v1.json"),
                        serde_json::to_vec_pretty(&output.coverage_calibration)?,
                    ),
                    (
                        staging.join("coverage_report_v1.json"),
                        serde_json::to_vec_pretty(&output.coverage_report)?,
                    ),
                    (
                        staging.join("source_manifest_v2.json"),
                        fs::read(&manifest)?,
                    ),
                ] {
                    trading_infra::storage::atomic_file::write_bytes(
                        &path,
                        &bytes,
                        trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
                        trading_infra::storage::atomic_file::Durability::Buffered,
                    )?;
                }
                fs::rename(&staging, &output_dir)?;
                Ok(())
            })();
            if persist_result.is_err() {
                let _ = fs::remove_dir_all(&staging);
            }
            persist_result?;
            print_path_risk_v2_volatility_training(&output);
            println!("输出 {}", output_dir.display());
        }
        TenMinutePathRiskCommand::PretrainReconstructed {
            dataset,
            output_dir,
            min_windows_per_phase,
            optimization_iterations,
            embargo_windows,
        } => {
            anyhow::ensure!(
                dataset.is_file(),
                "reconstructed Path Risk dataset is missing"
            );
            anyhow::ensure!(
                !output_dir.exists(),
                "reconstructed Path Risk output already exists: {}",
                output_dir.display()
            );
            let loaded = ten_minute_path_risk::load_reconstructed_path_risk_dataset(&dataset)?;
            let output = ten_minute_path_risk::train_path_risk_model_with_blockers(
                &loaded,
                &ten_minute_path_risk::PathRiskTrainingConfig {
                    min_windows_per_phase,
                    optimization_iterations,
                    embargo_windows,
                    ..ten_minute_path_risk::PathRiskTrainingConfig::default()
                },
                &[
                    "historical_reconstructed_not_future_oos".to_string(),
                    "liquidity_features_unavailable_in_public_archive".to_string(),
                ],
            )?;
            let parent = output_dir.parent().unwrap_or_else(|| Path::new("."));
            fs::create_dir_all(parent)?;
            let name = output_dir
                .file_name()
                .and_then(|value| value.to_str())
                .context("reconstructed Path Risk output name is invalid")?;
            let staging = parent.join(format!(".{name}.staging-{}", std::process::id()));
            anyhow::ensure!(!staging.exists(), "reconstructed Path Risk staging exists");
            fs::create_dir(&staging)?;
            let persist_result = (|| -> anyhow::Result<()> {
                ten_minute_path_risk::persist_path_risk_artifact_atomic(
                    &staging.join("path_risk_reconstructed_v1.json"),
                    &output,
                )?;
                for (path, bytes) in [
                    (
                        staging.join("dataset_manifest_v1.json"),
                        serde_json::to_vec_pretty(&loaded.manifest)?,
                    ),
                    (
                        staging.join("training_report_v1.json"),
                        serde_json::to_vec_pretty(&output.report)?,
                    ),
                ] {
                    trading_infra::storage::atomic_file::write_bytes(
                        &path,
                        &bytes,
                        trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
                        trading_infra::storage::atomic_file::Durability::Buffered,
                    )?;
                }
                fs::rename(&staging, &output_dir)?;
                Ok(())
            })();
            if persist_result.is_err() {
                let _ = fs::remove_dir_all(&staging);
            }
            persist_result?;
            print_path_risk_training_status(&output);
            println!("历史重建 · RESEARCH ONLY · NOT FUTURE OOS");
            println!("输出 {}", output_dir.display());
        }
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
            for (path, bytes) in [
                (
                    output_dir.join("dataset_manifest_v1.json"),
                    serde_json::to_vec_pretty(&dataset.manifest)?,
                ),
                (
                    output_dir.join("training_report_v1.json"),
                    serde_json::to_vec_pretty(&output.report)?,
                ),
            ] {
                anyhow::ensure!(
                    !path.exists(),
                    "PathRisk output already exists: {}",
                    path.display()
                );
                trading_infra::storage::atomic_file::write_bytes(
                    &path,
                    &bytes,
                    trading_infra::storage::atomic_file::WritePolicy::RejectExisting,
                    trading_infra::storage::atomic_file::Durability::Buffered,
                )?;
            }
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
        TenMinutePathRiskCommand::OosV2 { command } => match command {
            TenMinutePathRiskV2OosCommand::Init {
                candidate_dir,
                feature_tape,
                settlement_tape,
                output_dir,
            } => {
                ten_minute_path_risk_v2::initialize_path_risk_v2_future_oos(
                    &candidate_dir,
                    &feature_tape,
                    &settlement_tape,
                    &output_dir,
                )?;
                let state = ten_minute_path_risk_v2::load_path_risk_v2_future_state(&output_dir)?;
                let report = ten_minute_path_risk_v2::load_path_risk_v2_future_report(&output_dir)?;
                print_path_risk_v2_future_oos("已初始化", &state, &report, 0, 0);
                println!("运行目录 {}", output_dir.display());
            }
            TenMinutePathRiskV2OosCommand::Update { output_dir } => {
                let update = ten_minute_path_risk_v2::update_path_risk_v2_future_oos(&output_dir)?;
                print_path_risk_v2_future_oos(
                    "已更新",
                    &update.state,
                    &update.report,
                    update.added_predictions,
                    update.added_settlements,
                );
            }
            TenMinutePathRiskV2OosCommand::Status { output_dir } => {
                let state = ten_minute_path_risk_v2::load_path_risk_v2_future_state(&output_dir)?;
                let report = ten_minute_path_risk_v2::load_path_risk_v2_future_report(&output_dir)?;
                anyhow::ensure!(
                    state.identity_sha256 == report.identity_sha256,
                    "Path Risk V2 Future OOS state/report identity mismatch"
                );
                print_path_risk_v2_future_oos("状态", &state, &report, 0, 0);
            }
        },
    }
    Ok(())
}

fn print_path_risk_v2_future_oos(
    label: &str,
    state: &ten_minute_path_risk_v2::PathRiskV2FutureOosStateV1,
    report: &ten_minute_path_risk_v2::PathRiskV2FutureOosReportV1,
    added_predictions: usize,
    added_settlements: usize,
) {
    println!("[PathRisk V2 OOS] {label} · RESEARCH ONLY · NO TRADE");
    println!(
        "预测={} · 已结算={} · 完整窗口={} · 新增预测={} · 新增结算={}",
        report.prediction_rows,
        report.complete_rows,
        report.complete_windows,
        added_predictions,
        added_settlements
    );
    let latest = state.events.last().map_or("等待首个实时特征", |event| {
        if event.settlement.is_some() {
            "最新事件已结算"
        } else {
            "最新预测等待结算"
        }
    });
    println!(
        "状态={latest} · 发布门禁={}",
        if report.release_ready {
            "通过"
        } else {
            "未通过"
        }
    );
    println!(
        "阻断={}",
        if report.blockers.is_empty() {
            "无".to_string()
        } else {
            report.blockers.join(" | ")
        }
    );
}

fn print_path_risk_v2_volatility_training(
    output: &ten_minute_path_risk_v2::V2VolatilityHeadOutput,
) {
    println!("[PathRisk V2] 剩余波动与路径分位数 · 历史预训练 · RESEARCH ONLY · NO TRADE");
    for report in &output.report.phase_reports {
        let phase = match report.phase {
            ten_minute_path_risk_v2::PathRiskV2Phase::M2 => "M2",
            ten_minute_path_risk_v2::PathRiskV2Phase::M3 => "M3",
        };
        let v1 = report
            .v1_holdout_pinball
            .map_or_else(|| "N/A".to_string(), |value| format!("{value:.6}"));
        println!(
            "{phase} · 尺度={:?} · 分位模型={} · holdout={:.6} · 常数基线={:.6} · V1={v1}",
            report.selected_scale,
            output
                .phase_models
                .iter()
                .find(|model| model.phase == report.phase)
                .map_or("N/A", |model| model.selected_algorithm.as_str()),
            report.selected_holdout_pinball,
            report.phase_baseline_holdout_pinball,
        );
    }
    for comparison in output
        .coverage_report
        .comparisons
        .iter()
        .filter(|comparison| {
            comparison.regime.is_none()
                && (comparison.quantile == 0.8 || comparison.quantile == 0.95)
        })
    {
        let phase = match comparison.phase {
            ten_minute_path_risk_v2::PathRiskV2Phase::M2 => "M2",
            ten_minute_path_risk_v2::PathRiskV2Phase::M3 => "M3",
        };
        let side = match comparison.side {
            ten_minute_path_risk_v2::PathSideV1::Upper => "上冲",
            ten_minute_path_risk_v2::PathSideV1::Lower => "下探",
        };
        if let (Some(raw), Some(calibrated)) = (&comparison.raw, &comparison.calibrated) {
            println!(
                "{phase} {side} P{:.0} · 覆盖率 {:.1}%→{:.1}% · 目标 {:.1}% · Pinball {:.6}→{:.6}",
                comparison.quantile * 100.0,
                raw.empirical_coverage * 100.0,
                calibrated.empirical_coverage * 100.0,
                comparison.quantile * 100.0,
                raw.pinball_loss,
                calibrated.pinball_loss,
            );
        }
    }
    println!(
        "历史覆盖门禁={} · actionable=false · blockers={}",
        if output.coverage_report.historically_eligible_for_future_oos {
            "通过"
        } else {
            "未通过"
        },
        output.coverage_report.blockers.join(",")
    );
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
