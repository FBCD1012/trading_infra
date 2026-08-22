use std::path::{Path, PathBuf};

use crate::{cross_market_probability, poly_two_leg_report, ten_minute_pricing};

pub struct TenMinutePricingReportRequest {
    pub input: PathBuf,
    pub max_markout_lag_ms: i64,
    pub feature_version: String,
    pub protocol_hash: String,
    pub train_fraction: f64,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
    pub output_json: PathBuf,
}

pub struct PolyTwoLegReportRequest {
    pub input: PathBuf,
    pub train_fraction: f64,
    pub ece_bins: usize,
    pub bootstrap_iterations: usize,
    pub output_json: PathBuf,
    pub research_budget_bytes: u64,
}

pub fn run_cross_market_probability_report(path: &Path) -> anyhow::Result<()> {
    let report = cross_market_probability::build_report(path)?;
    println!("{}", cross_market_probability::format_report(&report));
    Ok(())
}

pub fn run_ten_minute_pricing_report(request: TenMinutePricingReportRequest) -> anyhow::Result<()> {
    let loaded = ten_minute_pricing::load_ten_minute_pricing_markouts_for_protocol(
        &request.input,
        request.max_markout_lag_ms,
        &request.feature_version,
        &request.protocol_hash,
    )?;
    let report = ten_minute_pricing::build_ten_minute_pricing_report(
        &loaded.accepted,
        ten_minute_pricing::TenMinutePricingReportConfig {
            train_fraction: request.train_fraction,
            ece_bins: request.ece_bins,
            bootstrap_iterations: request.bootstrap_iterations,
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
    let output_json = ten_minute_pricing::write_ten_minute_pricing_report_compressed(
        &report,
        &request.output_json,
    )?;
    println!("10分钟定价研究 JSON.GZ 已写入 {}", output_json.display());
    Ok(())
}

pub fn run_poly_two_leg_report(request: PolyTwoLegReportRequest) -> anyhow::Result<()> {
    let loaded = poly_two_leg_report::load_poly_two_leg_markouts(&request.input)?;
    let report = poly_two_leg_report::build_poly_two_leg_report(
        &loaded.rows,
        &loaded.source_files,
        poly_two_leg_report::PolyTwoLegReportConfig {
            train_fraction: request.train_fraction,
            training_event_count: None,
            ece_bins: request.ece_bins,
            bootstrap_iterations: request.bootstrap_iterations,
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
    let budget_root = request
        .output_json
        .parent()
        .unwrap_or_else(|| Path::new("artifacts/research_runs"));
    let output_json = poly_two_leg_report::write_poly_two_leg_report_compressed(
        &report,
        &request.output_json,
        budget_root,
        request.research_budget_bytes,
    )?;
    println!("两腿概率研究 JSON.GZ 已写入 {}", output_json.display());
    Ok(())
}
