use std::path::PathBuf;

use crate::config::Config;

pub mod advice;
pub mod advice_recorder;
pub mod calibration;
pub mod client;
pub mod conflict_review;
pub mod contract;
pub mod contract_recorder;
pub mod display;
pub mod dual_shadow;
pub mod dual_shadow_archive;
pub mod dual_shadow_recorder;
pub mod failure_analysis;
pub mod features;
pub mod forecast;
pub mod horizon;
pub mod input_audit_recorder;
pub mod joint_path;
pub mod joint_path_frame_recorder;
pub mod joint_path_input;
pub mod joint_path_model;
pub mod joint_path_monte_carlo;
pub mod joint_path_recorder;
pub mod journal;
pub mod monte_carlo;
pub mod monte_carlo_input;
pub mod monte_carlo_recorder;
pub mod path_display_state;
pub mod path_monte_carlo;
pub mod path_monte_carlo_recorder;
pub mod path_recorder;
pub mod probability;
pub mod recorder;
pub mod runtime;
pub mod runtime_probability;
pub mod settlement;
pub mod signal_lifecycle;
pub mod trade_reservoir;
pub mod zones;

pub async fn run(config: Config, liquidity_url: String, output_dir: PathBuf) -> anyhow::Result<()> {
    runtime::run(config, liquidity_url, output_dir).await
}
