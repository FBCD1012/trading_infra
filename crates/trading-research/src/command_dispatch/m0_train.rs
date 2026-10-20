use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use anyhow::Context;
use trading_core::{
    ten_minute_m0_model::{validate_m0_model, M0ModelKind},
    ten_minute_m0_probability::M0InternalFeature,
    ten_minute_m0_validation::M0ValidationRequirements,
};
use trading_infra::path_identity::paths_refer_same_location;

use crate::{
    microstructure_freeze, ten_minute_m0_cli, ten_minute_m0_dataset, ten_minute_m0_lead5m,
    ten_minute_m0_probability, ten_minute_m0_validation, ten_minute_pricing,
};

pub struct M0TrainRequest {
    pub markouts: PathBuf,
    pub dataset_dir: Option<PathBuf>,
    pub source_protocol_hash: String,
    pub feature_version: String,
    pub max_markout_lag_ms: i64,
    pub sample_capture_max_delay_ms: i64,
    pub poly_quote_max_age_ms: i64,
    pub model_protocol_hash: String,
    pub requirements: M0ValidationRequirements,
    pub internal_model: PathBuf,
    pub poly_model: PathBuf,
    pub validation_state: PathBuf,
    pub lead5m_dataset_dir: Option<PathBuf>,
    pub lead5m_model: Option<PathBuf>,
    pub lead5m_audit: Option<PathBuf>,
}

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

pub fn train(request: M0TrainRequest) -> anyhow::Result<()> {
    let canonical_dataset_training = request.dataset_dir.is_some();
    let canonical_dataset_dir = request.dataset_dir.clone();
    let (rows, eligible_internal_features, input_status) =
        if let Some(dataset_dir) = request.dataset_dir {
            let verified = ten_minute_m0_dataset::load_verified_m0_dataset(&dataset_dir)?;
            let blocked = M0InternalFeature::ALL
                .into_iter()
                .filter(|feature| !verified.eligible_internal_features.contains(feature))
                .map(|feature| feature.name())
                .collect::<Vec<_>>();
            let rows = ten_minute_m0_probability::training_rows_from_core_rows(
                &verified.core,
                request.poly_quote_max_age_ms,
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
            let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
                &request.markouts,
                request.max_markout_lag_ms,
                &request.feature_version,
                &request.source_protocol_hash,
            )?;
            let dataset = ten_minute_m0_probability::build_m0_dataset(
                &loaded,
                &request.source_protocol_hash,
                request.sample_capture_max_delay_ms,
            )?;
            let rows = ten_minute_m0_probability::training_rows_from_dataset(
                &dataset,
                request.poly_quote_max_age_ms,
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
    let trained = ten_minute_m0_probability::train_m0_models_with_eligible_internal_features(
        &rows,
        &request.model_protocol_hash,
        &ten_minute_m0_probability::M0TrainingConfig::default(),
        &eligible_internal_features,
    )?;
    println!("{input_status}");
    println!(
        "{}",
        ten_minute_m0_cli::format_m0_candidate_audits(
            "Internal",
            &trained.internal_candidate_audits,
        )
    );
    if !trained.poly_candidate_audits.is_empty() {
        println!(
            "{}",
            ten_minute_m0_cli::format_m0_candidate_audits("Poly", &trained.poly_candidate_audits,)
        );
    }
    let Some(selected_internal) = trained.internal_model.as_ref() else {
        if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) = (
            request.lead5m_dataset_dir.as_ref(),
            request.lead5m_model.as_ref(),
            request.lead5m_audit.as_ref(),
        ) {
            let core_dataset = canonical_dataset_dir
                .as_deref()
                .context("Lead5m training requires --dataset-dir")?;
            let lead = ten_minute_m0_lead5m::train_and_publish_lead5m_with_optional_internal(
                lead_dataset,
                core_dataset,
                None,
                lead_model,
                lead_audit,
                &ten_minute_m0_lead5m::Lead5mTrainingConfigV1::default(),
            )?;
            print_lead5m_training_result(&lead, lead_model, lead_audit);
        }
        println!("[M0状态] 无胜出模型 · 未覆盖已有模型 · 继续积累真实样本 · Paper/Live 未修改");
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
    let sealed_oos_report = ten_minute_m0_validation::evaluate_m0_future_oos(
        &trained.internal_sealed_oos,
        &trained.poly_sealed_oos,
        selected_internal.trained_through_ms,
        volatility_low_upper,
        volatility_mid_upper,
        &request.requirements,
    );
    let frozen_at_ms = chrono::Utc::now().timestamp_millis();
    let future_report = ten_minute_m0_validation::evaluate_m0_future_oos(
        &[],
        &[],
        frozen_at_ms,
        volatility_low_upper,
        volatility_mid_upper,
        &request.requirements,
    );
    let validation = ten_minute_m0_validation::M0ValidationStateV1 {
        schema_version: ten_minute_m0_validation::M0_VALIDATION_SCHEMA_VERSION.to_string(),
        protocol_hash: request.model_protocol_hash.clone(),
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
    anyhow::ensure!(
        !paths_refer_same_location(&request.internal_model, &request.poly_model)?
            && !paths_refer_same_location(&request.internal_model, &request.validation_state)?
            && !paths_refer_same_location(&request.poly_model, &request.validation_state)?,
        "M0 Internal, Poly, and validation artifact paths must be different"
    );
    if let (Some(lead_model), Some(lead_audit)) =
        (request.lead5m_model.as_ref(), request.lead5m_audit.as_ref())
    {
        for existing in [
            &request.internal_model,
            &request.poly_model,
            &request.validation_state,
        ] {
            anyhow::ensure!(
                !paths_refer_same_location(lead_model, existing)?
                    && !paths_refer_same_location(lead_audit, existing)?,
                "Lead5m artifacts must not overlap existing M0 artifacts"
            );
        }
        anyhow::ensure!(
            !paths_refer_same_location(lead_model, lead_audit)?,
            "Lead5m model and audit paths must be different"
        );
    }

    validate_m0_model(selected_internal)?;
    if let Some(model) = &trained.poly_model {
        validate_m0_model(model)?;
    }
    let _artifact_lock =
        microstructure_freeze::acquire_freeze_state_lock(&request.validation_state)?;
    ten_minute_m0_probability::persist_m0_model_atomic(
        &request.internal_model,
        selected_internal,
        M0ModelKind::Internal,
        &request.model_protocol_hash,
    )?;
    if let Some(model) = &trained.poly_model {
        ten_minute_m0_probability::persist_m0_model_atomic(
            &request.poly_model,
            model,
            M0ModelKind::PolyChallenger,
            &request.model_protocol_hash,
        )?;
    }
    ten_minute_m0_validation::persist_m0_validation_state_atomic(
        &request.validation_state,
        &validation,
        &request.model_protocol_hash,
    )?;

    if let (Some(lead_dataset), Some(lead_model), Some(lead_audit)) = (
        request.lead5m_dataset_dir,
        request.lead5m_model,
        request.lead5m_audit,
    ) {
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
        request.requirements.min_future_events
    );
    println!("Internal模型: {}", request.internal_model.display());
    println!("验证状态: {}", request.validation_state.display());
    Ok(())
}
