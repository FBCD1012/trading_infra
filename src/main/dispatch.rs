use anyhow::Context;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Component, Path, PathBuf},
    process::Command as ProcessCommand,
};
use trading_research::{ten_minute_m2, ten_minute_m4};
use trading_system::{
    alpha::M0ModelKind,
    app,
    archive::{self, ArchiveOptions},
    backtest::{self, BacktestEntryMode},
    config::Config,
    crowd_entry::{
        self,
        joint_path_model::{CrowdEntryJointPathArtifactV1, JointPathCalibrationStateV1},
        joint_path_monte_carlo::JointPathSimulationConfig,
    },
    daily_report,
    event_contract::SETTLEMENT_HORIZON_MINUTES,
    features::{poly_two_leg_time::SamplePhase, ten_minute_m0_probability::M0InternalFeature},
    governance::{self, GovernanceThresholds},
    liquidity::runtime,
    ops_report, optimization, replay,
    research::{
        alpha_context, cross_market_fusion_state, cross_market_fusion_training,
        cross_market_probability,
        crowd_entry_joint_path::{
            dataset::build_joint_frame_dataset,
            report::{
                ArtifactAcceptanceConfigV1, JointPathReportProvenanceV1, JointPathTrainingReportV1,
            },
            training::{
                JOINT_PATH_TRAINING_FEATURE_NAMES_V2, JointPathTrainingConfigV1,
                V5ComparisonSampleV1, train_joint_path_candidate,
            },
            walk_forward::PurgedWalkForwardConfigV1,
        },
        microstructure_asof_reversal, microstructure_edge, microstructure_freeze,
        poly_two_leg_report,
        ten_minute_candidates::{
            calibration::MarketSession, features as candidate_features, state as candidate_state,
        },
        ten_minute_m0_dataset, ten_minute_m0_lead5m, ten_minute_m0_lead5m_oos,
        ten_minute_m0_probability, ten_minute_m0_validation, ten_minute_path_risk,
        ten_minute_pricing,
    },
    risk_report, ruleset,
    settlement::{
        SettlementMaintenance, SqliteSettlementStore, format_trace, load_health, load_trace,
    },
    slo,
    strategy::liquidity_link::StrategyLiquidityLink,
};

use super::cli::*;

pub(super) fn load_required_config(path: &str) -> anyhow::Result<Config> {
    Config::load(path).with_context(|| format!("failed to load config {path}"))
}

#[path = "dispatch/crowd_entry_joint_path.rs"]
mod crowd_entry_joint_path;
#[cfg(test)]
use crowd_entry_joint_path::load_v5_comparison_samples;
#[path = "dispatch/governance.rs"]
mod governance_dispatch;
#[path = "dispatch/m0.rs"]
mod m0;
#[path = "dispatch/microstructure.rs"]
mod microstructure_dispatch;
#[path = "dispatch/operations.rs"]
mod operations;
#[path = "dispatch/research_reports.rs"]
mod research_reports;
#[path = "dispatch/runtime.rs"]
pub(super) mod runtime_dispatch;
#[path = "dispatch/ten_minute.rs"]
mod ten_minute;
pub(super) async fn dispatch(command: Command) -> anyhow::Result<()> {
    match command {
        command @ Command::CrowdEntryForecast { .. } => runtime_dispatch::dispatch(command).await?,
        Command::TenMinuteM2 { command } => ten_minute::dispatch_m2(command)?,
        Command::TenMinuteM4 { command } => ten_minute::dispatch_m4(command)?,
        Command::TenMinutePathRisk { command } => ten_minute::dispatch_path_risk(command)?,
        Command::CrowdEntryJointPath { command } => match command {
            CrowdEntryJointPathCommand::Build {
                states,
                markouts,
                v5_samples,
                candidate_artifact,
                promoted_artifact,
                report,
                paths,
            } => crowd_entry_joint_path::build(
                &states,
                &markouts,
                &v5_samples,
                &candidate_artifact,
                &promoted_artifact,
                &report,
                paths,
            )?,
            CrowdEntryJointPathCommand::Validate { artifact } => {
                crowd_entry_joint_path::validate(&artifact)?
            }
        },
        Command::ArchiveGeneration { command } => operations::dispatch_archive(command)?,
        command @ Command::Run { .. } => runtime_dispatch::dispatch(command).await?,
        command @ Command::Liquidity { .. } => runtime_dispatch::dispatch(command).await?,
        command @ Command::LiquidityServe { .. } => runtime_dispatch::dispatch(command).await?,
        command @ Command::PolymarketProbability { .. } => {
            runtime_dispatch::dispatch(command).await?
        }
        command @ Command::CrossMarketProbabilityReport { .. } => {
            research_reports::dispatch(command)?
        }
        command @ Command::TenMinutePricingReport { .. } => research_reports::dispatch(command)?,
        command @ Command::TenMinuteM0Train { .. } => m0::dispatch(command).await?,
        command @ Command::TenMinuteM0Probability { .. } => {
            runtime_dispatch::dispatch(command).await?
        }
        command @ Command::PolyTwoLegReport { .. } => research_reports::dispatch(command)?,
        command @ Command::CrossMarketFusionUpdate { .. } => research_reports::dispatch(command)?,
        command @ Command::TenMinuteCandidateUpdate { .. } => research_reports::dispatch(command)?,
        command @ Command::Backtest { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::Optimize { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::Ruleset { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::RiskReport { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::Governance { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::Slo { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::Replay { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::OpsReport { .. } => governance_dispatch::dispatch(command).await?,
        Command::SettlementTrace {
            id,
            config,
            database,
            json,
        } => operations::settlement_trace(id, config, database, json)?,
        command @ Command::TenMinuteM0BuildDataset { .. } => m0::dispatch(command).await?,
        command @ Command::TenMinuteM0BuildLead5mDataset { .. } => m0::dispatch(command).await?,
        command @ Command::TenMinuteM0Lead5mOos { .. } => m0::dispatch(command).await?,
        Command::SettlementCheck {
            config,
            database,
            json,
        } => operations::settlement_check(config, database, json)?,
        Command::SettlementMaintain {
            config,
            database,
            retention_days,
            batch_size,
            compact,
        } => {
            operations::settlement_maintain(config, database, retention_days, batch_size, compact)?
        }
        command @ Command::DailyReport { .. } => governance_dispatch::dispatch(command).await?,
        command @ Command::MicrostructureEdge { .. } => microstructure_dispatch::dispatch(command)?,
        command @ Command::MicrostructureAsofReversal { .. } => {
            microstructure_dispatch::dispatch(command)?
        }
        command @ Command::MicrostructureFreezeUpdate { .. } => {
            microstructure_dispatch::dispatch(command)?
        }
        command @ Command::AlphaContextEdge { .. } => microstructure_dispatch::dispatch(command)?,
    }
    Ok(())
}

pub(super) fn research_paths_refer_same_location(
    left: &Path,
    right: &Path,
) -> anyhow::Result<bool> {
    Ok(normalize_research_path(left)? == normalize_research_path(right)?)
}

fn normalize_research_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut lexical = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::Prefix(prefix) => lexical.push(prefix.as_os_str()),
            Component::RootDir => lexical.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                lexical.pop();
            }
            Component::Normal(part) => lexical.push(part),
        }
    }

    let mut existing = lexical.as_path();
    let mut missing = Vec::<OsString>::new();
    while !existing.exists() {
        let name = existing
            .file_name()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
        missing.push(name.to_os_string());
        existing = existing
            .parent()
            .with_context(|| format!("cannot resolve research path {}", path.display()))?;
    }
    let mut normalized = std::fs::canonicalize(existing)
        .with_context(|| format!("failed to resolve research path {}", path.display()))?;
    for component in missing.into_iter().rev() {
        normalized.push(component);
    }
    Ok(normalized)
}

fn render_research_output_path(
    template: &str,
    window_start_ms: Option<i64>,
    window_end_ms: Option<i64>,
) -> PathBuf {
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
    let window_start = window_start_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_start".to_string());
    let window_end = window_end_ms
        .map(|value| (value / 1_000).to_string())
        .unwrap_or_else(|| "window_end".to_string());
    PathBuf::from(
        template
            .replace("{timestamp}", &timestamp)
            .replace("{window_start}", &window_start)
            .replace("{window_end}", &window_end),
    )
}

fn parse_sample_phase(value: &str) -> Option<SamplePhase> {
    match value {
        "M0" | "m0" => Some(SamplePhase::M0),
        "M3" | "m3" => Some(SamplePhase::M3),
        "M5" | "m5" => Some(SamplePhase::M5),
        "M8" | "m8" => Some(SamplePhase::M8),
        _ => None,
    }
}

fn expected_poly_two_leg_event_ids(
    window_start_ms: i64,
    window_end_ms: i64,
) -> anyhow::Result<BTreeSet<String>> {
    const EVENT_MS: i64 = 600_000;
    anyhow::ensure!(
        window_end_ms - window_start_ms == 7_200_000,
        "cross-market fusion window must be exactly two hours"
    );
    anyhow::ensure!(
        window_start_ms.rem_euclid(EVENT_MS) == 0 && window_end_ms.rem_euclid(EVENT_MS) == 0,
        "cross-market fusion window must align to the ten-minute event grid"
    );
    Ok((window_start_ms..window_end_ms)
        .step_by(EVENT_MS as usize)
        .map(|event_start_ms| format!("poly-two-leg-event-v1-{event_start_ms}"))
        .collect())
}

fn complete_timed_poly_event_ids(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    expected_event_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    let expected_phases = BTreeSet::from([
        SamplePhase::M0,
        SamplePhase::M3,
        SamplePhase::M5,
        SamplePhase::M8,
    ]);
    expected_event_ids
        .iter()
        .filter(|event_id| {
            let phases = rows
                .iter()
                .filter(|row| row.timely && &row.event_cluster_id == *event_id)
                .filter_map(|row| parse_sample_phase(&row.sample_phase))
                .collect::<BTreeSet<_>>();
            phases == expected_phases
        })
        .cloned()
        .collect()
}

fn single_channel_version(
    rows: &[poly_two_leg_report::PolyTwoLegReportRow],
    value: impl Fn(&poly_two_leg_report::PolyTwoLegReportRow) -> &str,
) -> String {
    let versions = rows
        .iter()
        .map(value)
        .filter(|version| !version.is_empty())
        .collect::<BTreeSet<_>>();
    match versions.len() {
        0 => "unavailable".to_string(),
        1 => versions
            .into_iter()
            .next()
            .unwrap_or("unavailable")
            .to_string(),
        _ => format!(
            "mixed:{}",
            versions.into_iter().collect::<Vec<_>>().join("+")
        ),
    }
}

fn channel_versions_are_mixed(rows: &[poly_two_leg_report::PolyTwoLegReportRow]) -> bool {
    [
        single_channel_version(rows, |row| &row.markov_model_version),
        single_channel_version(rows, |row| &row.binance_model_version),
        single_channel_version(rows, |row| &row.fusion_model_version),
    ]
    .iter()
    .any(|version| version.starts_with("mixed:"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use trading_system::research::poly_two_leg_report::PolyTwoLegReportRow;

    #[test]
    fn v5_comparison_loader_rejects_ambiguous_event_labels() {
        let path = std::env::temp_dir().join(format!(
            "joint-path-v5-invalid-bool-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "signal_ts_ms,target_ts_ms,timely,final_p_up,event_up\n1000,601000,true,0.6,maybe\n",
        )
        .unwrap();

        let error = load_v5_comparison_samples(&path).unwrap_err();

        fs::remove_file(path).unwrap();
        assert!(error.to_string().contains("event_up"));
    }

    #[test]
    fn v5_comparison_loader_accepts_settlement_direction_and_skips_flat_rows() {
        let path = std::env::temp_dir().join(format!(
            "joint-path-v5-settlement-{}-{}.csv",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        fs::write(
            &path,
            "signal_ts_ms,target_ts_ms,timely,p_up,event_direction\n1000,601000,true,0.6,up\n2000,602000,true,0.5,flat\n3000,603000,false,0.4,down\n4000,604000,true,0.3,down\n",
        )
        .unwrap();

        let samples = load_v5_comparison_samples(&path).unwrap();

        fs::remove_file(path).unwrap();
        assert_eq!(samples.len(), 2);
        assert!(samples[0].event_up);
        assert!(!samples[1].event_up);
    }

    #[test]
    fn complete_timed_poly_event_ids_skips_late_events() {
        let complete_event = "poly-two-leg-event-v1-complete";
        let late_event = "poly-two-leg-event-v1-late";
        let mut rows = Vec::new();
        for phase in ["M0", "M3", "M5", "M8"] {
            rows.push(PolyTwoLegReportRow::from_complete_event(
                complete_event,
                phase,
                1_000,
                true,
                0.5,
                0.5,
                0.5,
            ));
            let mut late = PolyTwoLegReportRow::from_complete_event(
                late_event, phase, 1_000, true, 0.5, 0.5, 0.5,
            );
            late.timely = false;
            rows.push(late);
        }
        let expected = BTreeSet::from([complete_event.to_string(), late_event.to_string()]);

        assert_eq!(
            complete_timed_poly_event_ids(&rows, &expected),
            BTreeSet::from([complete_event.to_string()])
        );
    }
}
