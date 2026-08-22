use std::path::PathBuf;

use crate::{
    command_cli::TenMinuteM0Lead5mOosCommand, ten_minute_m0_lead5m, ten_minute_m0_lead5m_oos,
    ten_minute_m0_lead5m_oos_cli,
};

pub struct Lead5mDatasetRequest {
    pub core_dataset_dir: PathBuf,
    pub poly_markouts: PathBuf,
    pub output_dir: PathBuf,
    pub dataset_id: String,
    pub max_capture_delay_ms: i64,
    pub max_quote_age_ms: i64,
}

pub fn build_dataset(request: Lead5mDatasetRequest) -> anyhow::Result<()> {
    let result = ten_minute_m0_lead5m::build_lead5m_dataset(
        &request.core_dataset_dir,
        &request.poly_markouts,
        &request.output_dir,
        &ten_minute_m0_lead5m::Lead5mDatasetBuildConfigV1 {
            dataset_id: request.dataset_id,
            max_capture_delay_ms: request.max_capture_delay_ms,
            max_quote_age_ms: request.max_quote_age_ms,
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
    Ok(())
}

pub async fn dispatch_oos(command: TenMinuteM0Lead5mOosCommand) -> anyhow::Result<()> {
    match command {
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
                ten_minute_m0_lead5m_oos_cli::format_lead5m_future_files(&output_dir)?
            );
        }
        TenMinuteM0Lead5mOosCommand::Update {
            poly_markouts,
            output_dir,
        } => {
            let result =
                ten_minute_m0_lead5m_oos::update_lead5m_future_oos(&poly_markouts, &output_dir)?;
            println!(
                "{}",
                ten_minute_m0_lead5m_oos_cli::format_lead5m_future_report(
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
            ten_minute_m0_lead5m_oos_cli::run_lead5m_future_status(&output_dir, watch, interval_ms)
                .await?;
        }
    }
    Ok(())
}
